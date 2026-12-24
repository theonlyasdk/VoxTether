package com.asdk.voxtether

import android.Manifest
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.hardware.usb.UsbManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import java.io.File
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.ui.zIndex
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.ArrowForward
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
import org.json.JSONObject
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private var pendingQrRaw: String? = null
    private var pendingQr: QrPairing? = null
    private var scanMessage by mutableStateOf("")
    private var sending by mutableStateOf(false)
    private var showScanner by mutableStateOf(false)
    private var qrFlow by mutableStateOf(false)
    private var openScannerAfterPermissions by mutableStateOf(false)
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
    private var pendingInstallApk: File? = null
    private var onInstallPermissionResult: ((Boolean) -> Unit)? = null
    private val installPermission = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        val allowed = packageManager.canRequestPackageInstalls()
        onInstallPermissionResult?.invoke(allowed)
        if (allowed) {
            pendingInstallApk?.let { apk ->
                pendingInstallApk = null
                installUpdateApk(this, apk)
            }
        }
    }

    private fun openScanner() {
        scanMessage = ""
        showScanner = true
        cameraAllowed = checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
        if (!cameraAllowed) camera.launch(Manifest.permission.CAMERA)
    }

    private fun requestScan() {
        scanMessage = ""
        requestedMode = "Wi-Fi"
        val missing = requiredPermissions().filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
        if (missing.isEmpty()) {
            openScannerAfterPermissions = false
            openScanner()
        } else {
            openScannerAfterPermissions = true
            permissions.launch(missing.toTypedArray())
        }
    }

    private fun acceptQr(content: String) {
        if (!showScanner) return
        val parsed = runCatching { QrPairing.parse(content) }.getOrNull()
        if (parsed == null) {
            scanMessage = "Scan the Wi-Fi code shown in VoxTether on your computer."
            return
        }
        pendingQrRaw = content
        pendingQr = parsed
        qrFlow = true
        showScanner = false
        requestHosting("Wi-Fi")
    }

    private var requestedMode = "Wi-Fi"
    private var denied by mutableStateOf(false)
    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        denied = requiredPermissions().any { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
        if (!denied) {
            if (openScannerAfterPermissions && pendingQr == null) {
                openScannerAfterPermissions = false
                openScanner()
            } else {
                openScannerAfterPermissions = false
                startHosting(requestedMode)
            }
        }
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
            pendingQrRaw = null
            if (HostService.state.value.stage != "Searching" || HostService.state.value.mode != mode)
                startForegroundService(Intent(this, HostService::class.java).putExtra("mode", mode))
            if (qr != null) lifecycleScope.launch {
                sending = true
                scanMessage = "Contacting your computer…"
                val success = runCatching { qr.send(applicationContext) }.getOrDefault(false)
                sending = false
                if (success) qrFlow = false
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

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("pendingQrRaw", pendingQrRaw)
        outState.putBoolean("openScannerAfterPermissions", openScannerAfterPermissions)
        outState.putString("requestedMode", requestedMode)
        outState.putBoolean("qrFlow", qrFlow)
        outState.putBoolean("showScanner", showScanner)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState != null) {
            pendingQrRaw = savedInstanceState.getString("pendingQrRaw")
            pendingQr = pendingQrRaw?.let { runCatching { QrPairing.parse(it) }.getOrNull() }
            openScannerAfterPermissions = savedInstanceState.getBoolean("openScannerAfterPermissions", false)
            requestedMode = savedInstanceState.getString("requestedMode", "Wi-Fi")
            qrFlow = savedInstanceState.getBoolean("qrFlow", false)
            showScanner = savedInstanceState.getBoolean("showScanner", false)
            cameraAllowed = checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
        }
        enableEdgeToEdge()
        val tokens = JSONObject(assets.open("tokens.json").bufferedReader().use { it.readText() })
        val prefs = getSharedPreferences("settings", Context.MODE_PRIVATE)
        val peerPrefs = getSharedPreferences("peers", Context.MODE_PRIVATE)
        setContent {
            val state by HostService.state.collectAsState()
            var mode by remember {
                mutableStateOf(
                    if (voxAccessory() != null || hasUsbTether()) "USB"
                    else prefs.getString("mode", "Wi-Fi") ?: "Wi-Fi",
                )
            }
            var profile by remember { mutableStateOf(prefs.getString("profile", "Maximum")!!) }
            var visualization by remember { mutableStateOf(prefs.getString("visualization", "Bars")!!) }
            var hasPairedPeers by remember { mutableStateOf(peerPrefs.all.isNotEmpty()) }
            var autoHost by remember { mutableStateOf(prefs.getBoolean("auto_host", true)) }
            var autoHostAttempted by rememberSaveable { mutableStateOf(false) }
            DisposableEffect(prefs, peerPrefs) {
                val listener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { source, key ->
                    if (key == "visualization") visualization = source.getString(key, "Bars")!!
                }
                val peerListener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { source, _ ->
                    hasPairedPeers = source.all.isNotEmpty()
                }
                prefs.registerOnSharedPreferenceChangeListener(listener)
                peerPrefs.registerOnSharedPreferenceChangeListener(peerListener)
                onDispose {
                    prefs.unregisterOnSharedPreferenceChangeListener(listener)
                    peerPrefs.unregisterOnSharedPreferenceChangeListener(peerListener)
                }
            }
            var profileMenu by remember { mutableStateOf(false) }
            var menu by remember { mutableStateOf(false) }
            var showUsbHelp by remember { mutableStateOf(false) }
            var keepScreen by remember { mutableStateOf(prefs.getBoolean("keep", false)) }
            var themeMode by remember { mutableStateOf(prefs.getString("theme", "system") ?: "system") }
            var oledBackground by remember { mutableStateOf(prefs.getBoolean("oled", false)) }
            var autoUpdate by remember { mutableStateOf(prefs.getBoolean("auto_update", true)) }
            var autoUpdateAttempted by rememberSaveable { mutableStateOf(false) }
            var suppressVersionWarning by remember { mutableStateOf(prefs.getBoolean("suppress_version_warning", false)) }
            var dismissedMismatchSession by remember { mutableStateOf("") }
            var mismatchDontShowAgain by remember { mutableStateOf(false) }
            val appVersion = remember { appVersionName() }
            var availableUpdate by remember { mutableStateOf<ReleaseUpdate?>(null) }
            var showUpdateDialog by remember { mutableStateOf(false) }
            var checkingUpdate by remember { mutableStateOf(false) }
            var updateStatus by remember { mutableStateOf("") }
            var downloadingUpdate by remember { mutableStateOf(false) }
            var downloadProgress by remember { mutableStateOf<DownloadProgress?>(null) }
            var updateError by remember { mutableStateOf("") }
            var needsInstallPermission by remember { mutableStateOf(false) }
            var installPermissionPrompted by remember { mutableStateOf(false) }
            var showVisualPicker by remember { mutableStateOf(false) }
            val uiScope = rememberCoroutineScope()
            val armed = state.stage in listOf("Searching", "Connected", "Streaming")
            LaunchedEffect(state.stage, state.address) {
                hasPairedPeers = peerPrefs.all.isNotEmpty()
                if (!armed && !sending) qrFlow = false
                if (!armed || state.address != USB_DEBUG) showUsbHelp = false
                if (state.stage == "Idle" || state.stage == "Searching") {
                    dismissedMismatchSession = ""
                    mismatchDontShowAgain = false
                }
            }
            LaunchedEffect(autoUpdate) {
                if (autoUpdate && !autoUpdateAttempted) {
                    autoUpdateAttempted = true
                    val now = System.currentTimeMillis()
                    val lastVersion = prefs.getString("last_update_check_version", "") ?: ""
                    val versionUpdated = lastVersion.isNotEmpty() && lastVersion != appVersion
                    val last = if (versionUpdated) 0L else prefs.getLong("last_update_check", 0L)
                    if (now - last >= 24 * 3600_000L) {
                        val result = runCatching { checkLatestRelease(appVersion) }
                        result.onSuccess { found ->
                            prefs.edit()
                                .putLong("last_update_check", now)
                                .putString("last_update_check_version", appVersion)
                                .apply()
                            if (found != null) {
                                availableUpdate = found
                                pendingInstallApk = null
                                needsInstallPermission = false
                                installPermissionPrompted = false
                                updateStatus = "Update available: v${found.version}"
                                showUpdateDialog = true
                            }
                        }
                    }
                }
            }
            fun runManualUpdateCheck() {
                if (checkingUpdate || downloadingUpdate) {
                    showUpdateDialog = true
                    return
                }
                checkingUpdate = true
                updateStatus = "Checking for updates…"
                updateError = ""
                pendingInstallApk = null
                needsInstallPermission = false
                installPermissionPrompted = false
                showUpdateDialog = true
                uiScope.launch {
                    val result = runCatching { checkLatestRelease(appVersion) }
                    checkingUpdate = false
                    result.onSuccess { found ->
                        prefs.edit()
                            .putLong("last_update_check", System.currentTimeMillis())
                            .putString("last_update_check_version", appVersion)
                            .apply()
                        if (found != null) {
                            availableUpdate = found
                            updateStatus = "Update available: v${found.version}"
                            showUpdateDialog = true
                        } else {
                            availableUpdate = null
                            updateStatus = "Up to date (v$appVersion)"
                        }
                    }.onFailure { err ->
                        updateError = err.message ?: "Couldn’t check for updates"
                        updateStatus = updateError
                    }
                }
            }
            LaunchedEffect(hasPairedPeers, autoHost, state.stage, mode, showScanner, qrFlow) {
                if (hasPairedPeers && autoHost && !autoHostAttempted && state.stage == "Idle" &&
                    !showScanner && !qrFlow &&
                    requiredPermissions().all { checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }) {
                    autoHostAttempted = true
                    startHosting(mode)
                }
            }
            SideEffect {
                if (keepScreen && armed) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
            val systemDark = isSystemInDarkTheme()
            val dark = when (themeMode) {
                "light" -> false
                "dark" -> true
                else -> systemDark
            }
            LaunchedEffect(dark) {
                val barStyle = if (dark) SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
                else SystemBarStyle.light(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT)
                enableEdgeToEdge(statusBarStyle = barStyle, navigationBarStyle = barStyle)
            }
            val palette = tokens.getJSONObject(if (dark) "dark" else "light")
            fun color(name: String) = Color(android.graphics.Color.parseColor(palette.getString(name)))
            val backgroundColor = if (dark && oledBackground) Color.Black else color("background")
            val surfaceColor = if (dark && oledBackground) Color(0xFF1A221F) else color("surface")
            val scheme = (if (dark) darkColorScheme() else lightColorScheme()).copy(
                primary = color("accent"), onPrimary = color("onInk"),
                primaryContainer = color("accentContainer"), onPrimaryContainer = color("ink"),
                secondary = color("accent"), onSecondary = color("onInk"),
                secondaryContainer = color("accentContainer"), onSecondaryContainer = color("ink"),
                tertiary = color("live"), onTertiary = color("onInk"),
                tertiaryContainer = color("alternate"), onTertiaryContainer = color("live"),
                background = backgroundColor, onBackground = color("ink"),
                surface = surfaceColor, onSurface = color("ink"), onSurfaceVariant = color("muted"),
                surfaceVariant = color("alternate"), outline = color("muted"), outlineVariant = color("border"),
                error = color("danger"), onError = color("onInk"), errorContainer = color("alternate"),
                onErrorContainer = color("danger"), surfaceTint = Color.Transparent,
                surfaceContainer = surfaceColor, surfaceContainerLow = surfaceColor,
                surfaceContainerHigh = color("alternate"), surfaceContainerHighest = color("alternate"),
                surfaceContainerLowest = backgroundColor,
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
                headlineLarge = TextStyle(fontFamily = serif, fontSize = scale.getInt("headline").sp, lineHeight = 49.sp, letterSpacing = 0.sp),
                titleLarge = TextStyle(fontFamily = serif, fontSize = scale.getInt("title").sp, letterSpacing = 0.sp),
                titleMedium = TextStyle(fontFamily = sans, fontSize = scale.getInt("body").sp, lineHeight = 22.sp, fontWeight = FontWeight.Medium, letterSpacing = 0.sp),
                titleSmall = TextStyle(fontFamily = sans, fontSize = scale.getInt("label").sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, letterSpacing = 0.sp),
                bodyLarge = TextStyle(fontFamily = sans, fontSize = scale.getInt("body").sp, lineHeight = 22.sp, letterSpacing = 0.sp),
                bodyMedium = TextStyle(fontFamily = sans, fontSize = scale.getInt("body").sp, lineHeight = 21.sp, letterSpacing = 0.sp),
                bodySmall = TextStyle(fontFamily = sans, fontSize = scale.getInt("label").sp, lineHeight = 19.sp, letterSpacing = 0.sp),
                labelLarge = TextStyle(fontFamily = sans, fontSize = scale.getInt("label").sp, lineHeight = 20.sp, letterSpacing = 0.sp),
                labelMedium = TextStyle(fontFamily = sans, fontSize = 13.sp, lineHeight = 18.sp, letterSpacing = 0.sp),
                labelSmall = TextStyle(fontFamily = sans, fontSize = 12.sp, lineHeight = 16.sp, letterSpacing = 0.sp),
            )
            MaterialTheme(colorScheme = scheme, shapes = shapes, typography = typography) {
                Scaffold(containerColor = scheme.background, contentWindowInsets = WindowInsets.safeDrawing) { content ->
                    PageStack(Modifier.fillMaxSize().padding(content).consumeWindowInsets(content)) { page, open, back ->
                        Box(Modifier.fillMaxSize().padding(horizontal = padding)) {
                            Column(Modifier.fillMaxSize()) {
                                if (page == "Settings") {
                                    SettingsContent(prefs, keepScreen, { keepScreen = it }, autoHost, {
                                        autoHost = it
                                        prefs.edit().putBoolean("auto_host", it).apply()
                                    }, { hasPairedPeers = peerPrefs.all.isNotEmpty() }, open, armed, profile, visualization, {
                                        visualization = it
                                        prefs.edit().putString("visualization", it).putBoolean("stylePending", true).apply()
                                    }, themeMode, oledBackground, appVersion, autoUpdate, {
                                        autoUpdate = it
                                        prefs.edit().putBoolean("auto_update", it).apply()
                                    }, updateStatus, { runManualUpdateCheck() }) { profileMenu = true }
                                } else if (page == "App theme") {
                                    AppThemeContent(
                                        themeMode = themeMode,
                                        onThemeChange = { next ->
                                            themeMode = next
                                            prefs.edit().putString("theme", next).apply()
                                        },
                                        oled = oledBackground,
                                        onOledChange = { enabled ->
                                            oledBackground = enabled
                                            prefs.edit().putBoolean("oled", enabled).apply()
                                        },
                                    )
                                } else if (page == "Technical details") {
                                    TechnicalDetailsContent(state, state.routedInputId ?: prefs.getInt("microphone", 0), appVersion)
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
                                            if (it == "USB") {
                                                openScannerAfterPermissions = false
                                                pendingQr = null
                                                pendingQrRaw = null
                                                qrFlow = false
                                                HostService.clearQrAutoApprove()
                                            }
                                            menu = false
                                        }
                                    }
                                    var cachedFormat by remember { mutableStateOf(state.format) }
                                    if (state.format != null) cachedFormat = state.format
                                    val heroHeadline = when {
                                        denied -> "Permission needed"
                                        state.stage == "Searching" -> "Looking for clients…"
                                        state.stage == "Streaming" -> "You’re live"
                                        state.stage == "Connected" -> "Connected"
                                        state.stage == "Error" -> "Connection error"
                                        else -> "Ready to stream"
                                    }
                                    val heroSubtitle = when {
                                        denied -> "Allow microphone and local-network access to host."
                                        state.problem.isNotBlank() -> state.problem
                                        state.client.isNotBlank() -> state.client
                                        state.address == USB_DEBUG -> "Waiting for an authorized USB computer or USB tethering."
                                        state.address.isNotBlank() -> state.address
                                        selected == "USB" -> "Connect your phone with a USB cable."
                                        else -> "Connect both devices to the same Wi-Fi network."
                                    }
                                    Column(
                                        Modifier
                                            .weight(1f)
                                            .fillMaxWidth()
                                            .pageScroll()
                                            .padding(vertical = 28.dp)
                                            .animateContentSize(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)),
                                        verticalArrangement = Arrangement.Center,
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                    ) {
                                        Box(Modifier.size(56.dp), contentAlignment = Alignment.Center) {
                                            AnimatedContent(
                                                targetState = state.stage == "Searching",
                                                transitionSpec = {
                                                    (fadeIn(tween(200)) + scaleIn(
                                                        initialScale = 0.8f,
                                                        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
                                                    )).togetherWith(fadeOut(tween(140)) + scaleOut(targetScale = 0.8f))
                                                },
                                                contentAlignment = Alignment.Center,
                                                label = "heroStatusIcon",
                                            ) { searching ->
                                                if (searching) {
                                                    CircularProgressIndicator(
                                                        Modifier.size(27.dp),
                                                        color = scheme.secondary,
                                                        strokeWidth = 2.dp,
                                                    )
                                                } else {
                                                    Icon(
                                                        painterResource(R.drawable.waveform),
                                                        null,
                                                        Modifier.size(56.dp),
                                                        tint = scheme.primary,
                                                    )
                                                }
                                            }
                                        }
                                        Spacer(Modifier.height(14.dp))
                                        AnimatedContent(
                                            targetState = heroHeadline,
                                            transitionSpec = {
                                                fadeIn(tween(200)).togetherWith(fadeOut(tween(140)))
                                                    .using(SizeTransform(clip = false))
                                            },
                                            contentAlignment = Alignment.Center,
                                            label = "heroHeadline",
                                        ) { headline ->
                                            Text(
                                                headline,
                                                style = typography.headlineLarge,
                                                textAlign = TextAlign.Center,
                                            )
                                        }
                                        Spacer(Modifier.height(8.dp))
                                        AnimatedContent(
                                            targetState = heroSubtitle,
                                            transitionSpec = {
                                                fadeIn(tween(200)).togetherWith(fadeOut(tween(140)))
                                                    .using(SizeTransform(clip = false))
                                            },
                                            contentAlignment = Alignment.Center,
                                            label = "heroSubtitle",
                                        ) { subtitle ->
                                            Text(
                                                subtitle,
                                                Modifier.widthIn(max = 285.dp),
                                                color = scheme.onSurfaceVariant,
                                                textAlign = TextAlign.Center,
                                            )
                                        }
                                        AnimatedVisibility(
                                            visible = !armed,
                                            enter = fadeIn(tween(200)) + expandVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)),
                                            exit = fadeOut(tween(140)) + shrinkVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)),
                                        ) {
                                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                                Spacer(Modifier.height(24.dp))
                                                ActionButton("$profile quality",
                                                    Icons.Outlined.GraphicEq, { profileMenu = true },
                                                    colors = ButtonDefaults.textButtonColors(contentColor = scheme.onSurfaceVariant))
                                            }
                                        }
                                        AnimatedVisibility(
                                            visible = selected == "Wi-Fi" && (!armed || state.stage == "Searching"),
                                            enter = fadeIn(tween(200)) + expandVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)),
                                            exit = fadeOut(tween(140)) + shrinkVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)),
                                        ) {
                                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                                Spacer(Modifier.height(8.dp))
                                                AnimatedVisibility(
                                                    visible = !sending,
                                                    enter = fadeIn(tween(180)) + expandVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMedium)),
                                                    exit = fadeOut(tween(120)) + shrinkVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMedium)),
                                                ) {
                                                    if (!armed && !hasPairedPeers) {
                                                        ActionButton("Start hosting", Icons.Outlined.Mic, {
                                                            scanMessage = ""
                                                            openScannerAfterPermissions = false
                                                            pendingQr = null
                                                            pendingQrRaw = null
                                                            qrFlow = false
                                                            mode = "Wi-Fi"
                                                            requestHosting("Wi-Fi")
                                                        }, colors = ButtonDefaults.filledTonalButtonColors())
                                                    } else {
                                                        ActionButton("Scan PC QR code", Icons.Outlined.QrCodeScanner, {
                                                            requestScan()
                                                        }, colors = ButtonDefaults.filledTonalButtonColors())
                                                    }
                                                }
                                                if (scanMessage.isNotBlank()) Text(scanMessage, Modifier.padding(12.dp),
                                                    color = scheme.onSurfaceVariant, textAlign = TextAlign.Center)
                                            }
                                        }
                                        AnimatedVisibility(
                                            visible = state.format != null,
                                            enter = fadeIn(tween(220)) + expandVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)) + scaleIn(initialScale = 0.96f),
                                            exit = fadeOut(tween(160)) + shrinkVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)) + scaleOut(targetScale = 0.96f),
                                        ) {
                                            cachedFormat?.let { activeFormat ->
                                                Column {
                                                    Spacer(Modifier.height(20.dp))
                                                    Surface(Modifier.fillMaxWidth(), shape = shapes.medium) {
                                                        Column(Modifier.padding(16.dp)) {
                                                            val statusText = when {
                                                                state.muted -> "Muted"
                                                                state.pcStatus.isNotBlank() -> state.pcStatus
                                                                else -> "Streaming"
                                                            }
                                                            val statusColor by animateColorAsState(
                                                                if (state.muted) scheme.error else scheme.tertiary,
                                                                tween(200),
                                                                label = "streamStatusColor",
                                                            )
                                                            val metricStyle = typography.labelLarge.copy(fontFeatureSettings = "tnum")
                                                            Box(Modifier.fillMaxWidth().height(24.dp), contentAlignment = Alignment.CenterStart) {
                                                                Text(statusText, color = statusColor, maxLines = 1, softWrap = false,
                                                                    overflow = TextOverflow.Ellipsis)
                                                            }
                                                            Spacer(Modifier.height(8.dp))
                                                            LiveWaveform(visualization) { showVisualPicker = true }
                                                            Spacer(Modifier.height(8.dp))
                                                            Box(Modifier.fillMaxWidth().height(22.dp), contentAlignment = Alignment.CenterStart) {
                                                                Text(formatSummary(activeFormat), style = metricStyle, maxLines = 1,
                                                                    softWrap = false, overflow = TextOverflow.Ellipsis)
                                                            }
                                                            Box(Modifier.fillMaxWidth().height(22.dp), contentAlignment = Alignment.CenterStart) {
                                                                val rttText = state.rttMs?.let { latency -> "Connection latency $latency ms" }
                                                                    ?: "Connection latency – ms"
                                                                Text(rttText, style = metricStyle, maxLines = 1,
                                                                    softWrap = false, overflow = TextOverflow.Ellipsis)
                                                            }
                                                            Spacer(Modifier.height(8.dp))
                                                            MuteButton(
                                                                muted = state.muted,
                                                                onToggle = {
                                                                    command(if (state.muted) HostService.UNMUTE else HostService.MUTE)
                                                                },
                                                                modifier = Modifier.fillMaxWidth(),
                                                            )
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    val accessory = voxAccessory()
                                    val showUsbBar = selected == "USB" &&
                                        (armed || accessory != null) &&
                                        (state.address.isBlank() || state.address == USB_DEBUG) &&
                                        state.client.isEmpty()
                                    AnimatedVisibility(
                                        visible = showUsbBar,
                                        enter = fadeIn(tween(200)) + expandVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)),
                                        exit = fadeOut(tween(140)) + shrinkVertically(spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)),
                                    ) {
                                        val needsAccess = accessory != null && !hasAccessoryAccess(accessory)
                                        val usbState = when {
                                            needsAccess -> 0
                                            state.address == USB_DEBUG && !showUsbHelp -> 1
                                            state.address == USB_DEBUG -> 2
                                            else -> 3
                                        }
                                        AnimatedContent(
                                            targetState = usbState,
                                            transitionSpec = {
                                                fadeIn(tween(180)).togetherWith(fadeOut(tween(120)))
                                                    .using(SizeTransform(clip = false))
                                            },
                                            contentAlignment = Alignment.Center,
                                            label = "usbActionBar",
                                        ) { step ->
                                            when (step) {
                                                0 -> ActionButton(
                                                    "Allow USB accessory",
                                                    Icons.Outlined.Usb,
                                                    {
                                                        if (accessory != null) {
                                                            val result = PendingIntent.getBroadcast(this@MainActivity, 8,
                                                                Intent("com.asdk.voxtether.ACCESSORY_PERMISSION").setPackage(packageName),
                                                                PendingIntent.FLAG_IMMUTABLE)
                                                            getSystemService(UsbManager::class.java).requestPermission(accessory, result)
                                                        }
                                                    },
                                                    Modifier.fillMaxWidth(),
                                                )
                                                1 -> ActionButton(
                                                    "USB troubleshooting",
                                                    Icons.AutoMirrored.Outlined.HelpOutline,
                                                    { showUsbHelp = true },
                                                    Modifier.fillMaxWidth(),
                                                    ButtonDefaults.textButtonColors(contentColor = scheme.onSurfaceVariant),
                                                )
                                                2 -> Column(
                                                    Modifier.fillMaxWidth().padding(bottom = 4.dp),
                                                    horizontalAlignment = Alignment.CenterHorizontally,
                                                ) {
                                                    Text("Use USB tethering if this computer doesn’t have ADB.",
                                                        color = scheme.onSurfaceVariant, style = typography.labelLarge,
                                                        textAlign = TextAlign.Center)
                                                    Spacer(Modifier.height(6.dp))
                                                    ActionButton("Open USB settings", Icons.Outlined.Usb, { openTethering() },
                                                        Modifier.fillMaxWidth())
                                                }
                                                else -> ActionButton("Open USB settings", Icons.Outlined.Usb, { openTethering() },
                                                    Modifier.fillMaxWidth())
                                            }
                                        }
                                    }
                                    HostingDock(
                                        armed = armed,
                                        selected = selected,
                                        denied = denied,
                                        hasPairedPeers = hasPairedPeers,
                                        onOpenTransportMenu = { menu = true },
                                        onPrimaryClick = {
                                            scanMessage = ""
                                            when {
                                                armed -> {
                                                    autoHostAttempted = true
                                                    qrFlow = false
                                                    openScannerAfterPermissions = false
                                                    pendingQr = null
                                                    pendingQrRaw = null
                                                    showUsbHelp = false
                                                    command(HostService.STOP)
                                                }
                                                denied -> if (openScannerAfterPermissions) requestScan() else requestHosting(selected)
                                                selected == "Wi-Fi" && !hasPairedPeers -> requestScan()
                                                else -> {
                                                    qrFlow = false
                                                    requestHosting(selected)
                                                }
                                            }
                                        },
                                    )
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
                        { profileMenu = false }) {
                        profile = it
                        prefs.edit().putString("profile", it).apply()
                        profileMenu = false
                    }
                }
                if (showVisualPicker && state.pairing.isEmpty()) {
                    VisualizationSheet(visualization, { showVisualPicker = false }) {
                        visualization = it
                        prefs.edit().putString("visualization", it).putBoolean("stylePending", true).apply()
                        showVisualPicker = false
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
                val mismatchSessionKey = "${state.client}:${state.peerVersion}"
                if ((state.stage == "Connected" || state.stage == "Streaming") &&
                    state.versionMismatch &&
                    !suppressVersionWarning &&
                    dismissedMismatchSession != mismatchSessionKey &&
                    state.pairing.isEmpty() &&
                    !showUpdateDialog
                ) {
                    AlertDialog(
                        onDismissRequest = {
                            if (mismatchDontShowAgain) {
                                suppressVersionWarning = true
                                prefs.edit().putBoolean("suppress_version_warning", true).apply()
                            }
                            dismissedMismatchSession = mismatchSessionKey
                        },
                        icon = { Icon(Icons.Outlined.WarningAmber, null, tint = scheme.primary) },
                        title = { Text("Version mismatch") },
                        text = {
                            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                Text(
                                    if (state.peerVersion.isNotBlank())
                                        "Phone is running v$appVersion while desktop is running v${state.peerVersion}. Update both apps for the best compatibility."
                                    else
                                        "Desktop is running an older version of VoxTether while your phone is running v$appVersion. Update both apps for the best compatibility."
                                )
                                Row(
                                    Modifier
                                        .fillMaxWidth()
                                        .clip(shapes.small)
                                        .clickable { mismatchDontShowAgain = !mismatchDontShowAgain }
                                        .padding(vertical = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Checkbox(
                                        checked = mismatchDontShowAgain,
                                        onCheckedChange = { mismatchDontShowAgain = it },
                                    )
                                    Text("Don’t show again")
                                }
                            }
                        },
                        confirmButton = {
                            ActionButton(
                                "Continue",
                                Icons.Outlined.Check,
                                {
                                    if (mismatchDontShowAgain) {
                                        suppressVersionWarning = true
                                        prefs.edit().putBoolean("suppress_version_warning", true).apply()
                                    }
                                    dismissedMismatchSession = mismatchSessionKey
                                },
                                Modifier.fillMaxWidth(),
                                ButtonDefaults.buttonColors(),
                            )
                        },
                    )
                }
                val update = availableUpdate
                if (showUpdateDialog) {
                    fun dismissUpdateDialog() {
                        if (!downloadingUpdate) {
                            showUpdateDialog = false
                            installPermissionPrompted = false
                        }
                    }
                    AlertDialog(
                        onDismissRequest = ::dismissUpdateDialog,
                        icon = {
                            val dialogIcon = if (needsInstallPermission) Icons.Outlined.InstallMobile
                            else Icons.Outlined.SystemUpdate
                            Icon(dialogIcon, null, tint = scheme.primary)
                        },
                        title = {
                            Text(
                                when {
                                    checkingUpdate -> "Checking for updates"
                                    update == null && updateError.isNotBlank() -> "Update check failed"
                                    update == null -> "Up to date"
                                    needsInstallPermission -> "Ready to install"
                                    else -> "Update available"
                                },
                                textAlign = TextAlign.Center,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        },
                        text = {
                            Column(
                                Modifier.fillMaxWidth(),
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                when {
                                    checkingUpdate -> {
                                        Box(
                                            Modifier
                                                .fillMaxWidth()
                                                .padding(vertical = 24.dp),
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            CircularProgressIndicator()
                                        }
                                    }
                                    update == null -> {
                                        Text(
                                            if (updateError.isNotBlank()) updateError
                                            else "You’re running the latest version of VoxTether (v$appVersion).",
                                            color = if (updateError.isNotBlank()) scheme.error else scheme.onSurfaceVariant,
                                            textAlign = TextAlign.Center,
                                            modifier = Modifier.fillMaxWidth(),
                                        )
                                    }
                                    else -> {
                                        Row(
                                            Modifier.fillMaxWidth(),
                                            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            Text(
                                                "v$appVersion",
                                                style = typography.titleMedium.copy(fontFeatureSettings = "tnum"),
                                                color = scheme.onSurfaceVariant,
                                            )
                                            Icon(
                                                Icons.AutoMirrored.Outlined.ArrowForward,
                                                contentDescription = "to",
                                                modifier = Modifier.size(16.dp),
                                                tint = scheme.onSurfaceVariant,
                                            )
                                            Text(
                                                "v${update.version}",
                                                style = typography.titleMedium.copy(
                                                    fontWeight = FontWeight.SemiBold,
                                                    fontFeatureSettings = "tnum",
                                                ),
                                                color = scheme.primary,
                                            )
                                        }
                                        if (update.sizeBytes > 0L) {
                                            Text(
                                                "Download size: ${formatBytes(update.sizeBytes)}",
                                                style = typography.labelLarge.copy(fontFeatureSettings = "tnum"),
                                                color = scheme.onSurfaceVariant,
                                                textAlign = TextAlign.Center,
                                                modifier = Modifier.fillMaxWidth(),
                                            )
                                        }
                                        if (update.notes.isNotBlank()) {
                                            Surface(
                                                color = scheme.surfaceVariant.copy(alpha = 0.5f),
                                                shape = shapes.small,
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .heightIn(max = 220.dp),
                                            ) {
                                                Box(
                                                    Modifier
                                                        .fillMaxWidth()
                                                        .verticalScroll(rememberScrollState())
                                                        .padding(12.dp),
                                                ) {
                                                    MarkdownText(
                                                        markdown = update.notes,
                                                        modifier = Modifier.fillMaxWidth(),
                                                    )
                                                }
                                            }
                                        }
                                        if (downloadingUpdate) {
                                            val progress = downloadProgress
                                            val fraction = progress?.fraction
                                            if (fraction != null) {
                                                LinearProgressIndicator(
                                                    progress = { fraction },
                                                    modifier = Modifier.fillMaxWidth(),
                                                )
                                            } else {
                                                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                                            }
                                            val metricStyle = typography.labelLarge.copy(fontFeatureSettings = "tnum")
                                            val sizeText = when {
                                                progress == null -> "Starting…"
                                                progress.totalBytes > 0L -> "${formatBytes(progress.downloadedBytes)} / ${formatBytes(progress.totalBytes)}"
                                                else -> formatBytes(progress.downloadedBytes)
                                            }
                                            val speedText = if (progress != null && progress.bytesPerSecond > 0L) {
                                                "${formatBytes(progress.bytesPerSecond)}/s"
                                            } else {
                                                ""
                                            }
                                            Row(
                                                Modifier.fillMaxWidth(),
                                                horizontalArrangement = Arrangement.SpaceBetween,
                                                verticalAlignment = Alignment.CenterVertically,
                                            ) {
                                                Text(sizeText, style = metricStyle, color = scheme.onSurfaceVariant)
                                                if (speedText.isNotEmpty()) {
                                                    Text(speedText, style = metricStyle, color = scheme.onSurfaceVariant)
                                                }
                                            }
                                        }
                                        if (needsInstallPermission && installPermissionPrompted) {
                                            Text(
                                                "Allow VoxTether to install app updates in Android settings to continue updating.",
                                                style = typography.labelLarge,
                                                color = scheme.primary,
                                                textAlign = TextAlign.Center,
                                                modifier = Modifier.fillMaxWidth(),
                                            )
                                        }
                                        if (updateError.isNotBlank()) {
                                            Text(
                                                updateError,
                                                style = typography.labelLarge,
                                                color = scheme.error,
                                                textAlign = TextAlign.Center,
                                                modifier = Modifier.fillMaxWidth(),
                                            )
                                        }
                                    }
                                }
                            }
                        },
                        confirmButton = {
                            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                when {
                                    checkingUpdate -> {
                                        ActionButton("Close", Icons.Outlined.Close, ::dismissUpdateDialog, Modifier.fillMaxWidth())
                                    }
                                    update == null -> {
                                        if (updateError.isNotBlank()) {
                                            ActionButton(
                                                "Retry",
                                                Icons.Outlined.Refresh,
                                                { runManualUpdateCheck() },
                                                Modifier.fillMaxWidth(),
                                                ButtonDefaults.buttonColors(),
                                            )
                                        }
                                        ActionButton("Close", Icons.Outlined.Close, ::dismissUpdateDialog, Modifier.fillMaxWidth())
                                    }
                                    needsInstallPermission -> {
                                        if (installPermissionPrompted) {
                                            ActionButton(
                                                "Open Settings",
                                                Icons.Outlined.Settings,
                                                {
                                                    Toast.makeText(
                                                        this@MainActivity,
                                                        "Enable \"Allow from this source\" to continue updating",
                                                        Toast.LENGTH_LONG,
                                                    ).show()
                                                    val intent = Intent(
                                                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                                        Uri.parse("package:$packageName"),
                                                    )
                                                    onInstallPermissionResult = { allowed ->
                                                        needsInstallPermission = !allowed
                                                        if (allowed) {
                                                            installPermissionPrompted = false
                                                            showUpdateDialog = false
                                                        }
                                                    }
                                                    installPermission.launch(intent)
                                                },
                                                Modifier.fillMaxWidth(),
                                                ButtonDefaults.buttonColors(),
                                            )
                                        } else {
                                            ActionButton(
                                                "Install Now",
                                                Icons.Outlined.InstallMobile,
                                                {
                                                    val apk = pendingInstallApk
                                                    if (apk != null && packageManager.canRequestPackageInstalls()) {
                                                        needsInstallPermission = false
                                                        showUpdateDialog = false
                                                        pendingInstallApk = null
                                                        installUpdateApk(this@MainActivity, apk)
                                                    } else {
                                                        installPermissionPrompted = true
                                                    }
                                                },
                                                Modifier.fillMaxWidth(),
                                                ButtonDefaults.buttonColors(),
                                            )
                                        }
                                    }
                                    else -> {
                                        ActionButton(
                                            if (downloadingUpdate) "Downloading…" else "Download & install",
                                            Icons.Outlined.Download,
                                            {
                                                if (downloadingUpdate) return@ActionButton
                                                downloadingUpdate = true
                                                downloadProgress = DownloadProgress(0L, update.sizeBytes, 0L)
                                                updateError = ""
                                                installPermissionPrompted = false
                                                uiScope.launch {
                                                    val result = runCatching {
                                                        downloadUpdateApk(this@MainActivity, update, appVersion) { p ->
                                                            downloadProgress = p
                                                        }
                                                    }
                                                    downloadingUpdate = false
                                                    result.onSuccess { apk ->
                                                        if (packageManager.canRequestPackageInstalls()) {
                                                            showUpdateDialog = false
                                                            installUpdateApk(this@MainActivity, apk)
                                                        } else {
                                                            pendingInstallApk = apk
                                                            needsInstallPermission = true
                                                            installPermissionPrompted = false
                                                        }
                                                    }.onFailure { err ->
                                                        updateError = err.message ?: "Download failed"
                                                    }
                                                }
                                            },
                                            Modifier.fillMaxWidth(),
                                            ButtonDefaults.buttonColors(),
                                        )
                                    }
                                }
                                if (!downloadingUpdate && !checkingUpdate && update != null) {
                                    ActionButton("Later", Icons.Outlined.Close, ::dismissUpdateDialog,
                                        Modifier.fillMaxWidth())
                                }
                            }
                        },
                    )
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
private fun HostingDock(
    armed: Boolean,
    selected: String,
    denied: Boolean,
    hasPairedPeers: Boolean,
    onOpenTransportMenu: () -> Unit,
    onPrimaryClick: () -> Unit,
) {
    val scheme = MaterialTheme.colorScheme
    val armedMorph by animateFloatAsState(
        targetValue = if (armed) 1f else 0f,
        animationSpec = spring(dampingRatio = 0.88f, stiffness = Spring.StiffnessMediumLow),
        label = "dockArmedMorph",
    )
    val labelReveal = (1f - armedMorph * 1.65f).coerceIn(0f, 1f)
    val transportIcon = if (selected == "USB") Icons.Outlined.Usb else Icons.Outlined.Wifi
    val leftInteraction = remember { MutableInteractionSource() }
    val leftPressed by leftInteraction.collectIsPressedAsState()
    val leftScale by animateFloatAsState(
        targetValue = if (leftPressed && !armed) 0.95f else 1f,
        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
        label = "dockTransportScale",
    )
    val leftCorner by animateDpAsState(
        targetValue = if (leftPressed && !armed) 16.dp else 24.dp,
        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
        label = "dockTransportCorner",
    )
    val leftBg by animateColorAsState(
        targetValue = if (armed) scheme.surfaceVariant.copy(alpha = 0.55f) else Color.Transparent,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "dockTransportBg",
    )
    val leftFg by animateColorAsState(
        targetValue = if (armed) scheme.onSurface else scheme.primary,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "dockTransportFg",
    )
    val primaryLabel = when {
        armed -> "Stop hosting"
        denied -> "Allow access"
        selected == "Wi-Fi" && !hasPairedPeers -> "Scan PC QR code"
        else -> "Start hosting"
    }
    val primaryIcon = when {
        armed -> Icons.Outlined.Stop
        denied -> Icons.Outlined.LockOpen
        selected == "Wi-Fi" && !hasPairedPeers -> Icons.Outlined.QrCodeScanner
        else -> Icons.Outlined.Mic
    }
    Surface(
        shape = RoundedCornerShape(100.dp),
        color = scheme.surface,
        border = androidx.compose.foundation.BorderStroke(1.dp, scheme.outlineVariant),
        modifier = Modifier.fillMaxWidth().padding(vertical = 14.dp),
    ) {
        Layout(
            modifier = Modifier.fillMaxWidth().padding(7.dp),
            content = {
                Surface(
                    onClick = onOpenTransportMenu,
                    enabled = !armed,
                    interactionSource = leftInteraction,
                    shape = RoundedCornerShape(leftCorner),
                    color = leftBg,
                    contentColor = leftFg,
                    modifier = Modifier
                        .heightIn(min = 48.dp)
                        .graphicsLayer {
                            scaleX = leftScale
                            scaleY = leftScale
                        },
                ) {
                    Row(
                        Modifier
                            .heightIn(min = 48.dp)
                            .padding(horizontal = (12.dp * labelReveal).coerceAtLeast(0.dp)),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.Center,
                    ) {
                        AnimatedContent(
                            targetState = transportIcon,
                            transitionSpec = {
                                (fadeIn(tween(180)) + scaleIn(
                                    initialScale = 0.78f,
                                    animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
                                )).togetherWith(fadeOut(tween(120)) + scaleOut(targetScale = 0.78f))
                                    .using(SizeTransform(clip = false))
                            },
                            contentAlignment = Alignment.Center,
                            label = "dockTransportIcon",
                        ) { icon ->
                            Icon(icon, if (armed) selected else null, Modifier.size(20.dp))
                        }
                        if (labelReveal > 0.01f) {
                            Layout(
                                modifier = Modifier
                                    .clipToBounds()
                                    .graphicsLayer { alpha = labelReveal },
                                content = {
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        Spacer(Modifier.width(8.dp))
                                        AnimatedContent(
                                            targetState = selected,
                                            transitionSpec = {
                                                (fadeIn(tween(180)) + slideInVertically { it / 4 })
                                                    .togetherWith(fadeOut(tween(120)) + slideOutVertically { -it / 4 })
                                                    .using(SizeTransform(clip = false))
                                            },
                                            contentAlignment = Alignment.Center,
                                            label = "dockTransportLabel",
                                        ) { modeLabel ->
                                            Text(
                                                modeLabel,
                                                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Medium),
                                                maxLines = 1,
                                                softWrap = false,
                                            )
                                        }
                                    }
                                },
                            ) { measurables, constraints ->
                                val placeable = measurables.first().measure(constraints.copy(minWidth = 0))
                                val width = (placeable.width * labelReveal).roundToInt()
                                layout(width, placeable.height) {
                                    placeable.placeRelative(0, 0)
                                }
                            }
                        }
                    }
                }
                ActionButton(
                    primaryLabel,
                    primaryIcon,
                    onPrimaryClick,
                    Modifier.fillMaxWidth(),
                    ButtonDefaults.buttonColors(),
                )
            },
        ) { measurables, constraints ->
            val totalWidth = constraints.maxWidth
            val gapPx = 8.dp.roundToPx()
            val compactLeftPx = 48.dp.roundToPx().coerceAtMost(totalWidth)
            val expandedLeftPx = ((totalWidth - gapPx).coerceAtLeast(0) * 0.4f).roundToInt()
            val minLeftPx = (compactLeftPx - 2.dp.roundToPx()).coerceAtLeast(0)
            val maxLeftPx = maxOf(minLeftPx, (totalWidth - gapPx - compactLeftPx).coerceAtLeast(minLeftPx))
            val leftWidthPx = (expandedLeftPx + (compactLeftPx - expandedLeftPx) * armedMorph)
                .roundToInt()
                .coerceIn(minLeftPx, maxLeftPx)
            val rightWidthPx = (totalWidth - gapPx - leftWidthPx).coerceAtLeast(0)
            val minH = 48.dp.roundToPx()
            val leftPlaceable = measurables[0].measure(
                Constraints(minWidth = leftWidthPx, maxWidth = leftWidthPx, minHeight = minH, maxHeight = constraints.maxHeight),
            )
            val rightPlaceable = measurables[1].measure(
                Constraints(minWidth = rightWidthPx, maxWidth = rightWidthPx, minHeight = minH, maxHeight = constraints.maxHeight),
            )
            val height = maxOf(leftPlaceable.height, rightPlaceable.height)
            layout(totalWidth, height) {
                leftPlaceable.placeRelative(0, (height - leftPlaceable.height) / 2)
                rightPlaceable.placeRelative(leftWidthPx + gapPx, (height - rightPlaceable.height) / 2)
            }
        }
    }
}

@Composable
private fun MuteButton(
    muted: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val pressed by interactionSource.collectIsPressedAsState()
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.95f else 1f,
        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
        label = "muteScale",
    )
    val cornerRadius by animateDpAsState(
        targetValue = when {
            pressed -> 14.dp
            muted -> 16.dp
            else -> 24.dp
        },
        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
        label = "muteCorner",
    )
    val colors = MaterialTheme.colorScheme
    val containerColor by animateColorAsState(
        targetValue = if (muted) colors.errorContainer else colors.secondaryContainer,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "muteBg",
    )
    val contentColor by animateColorAsState(
        targetValue = if (muted) colors.onErrorContainer else colors.onSecondaryContainer,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "muteFg",
    )
    Surface(
        onClick = onToggle,
        interactionSource = interactionSource,
        shape = RoundedCornerShape(cornerRadius),
        color = containerColor,
        contentColor = contentColor,
        modifier = modifier
            .heightIn(min = 48.dp)
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
            }
            .semantics {
                contentDescription = if (muted) "Tap to unmute microphone" else "Tap to mute microphone"
            },
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            AnimatedContent(
                targetState = muted,
                transitionSpec = {
                    (fadeIn(tween(180)) + scaleIn(
                        initialScale = 0.78f,
                        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
                    )).togetherWith(fadeOut(tween(120)) + scaleOut(targetScale = 0.78f))
                        .using(SizeTransform(clip = false))
                },
                contentAlignment = Alignment.Center,
                label = "muteIcon",
            ) { isMuted ->
                Icon(if (isMuted) Icons.Outlined.MicOff else Icons.Outlined.Mic, null, Modifier.size(18.dp))
            }
            Spacer(Modifier.width(8.dp))
            AnimatedContent(
                targetState = muted,
                transitionSpec = {
                    (fadeIn(tween(200)) + scaleIn(
                        initialScale = 0.94f,
                        animationSpec = spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMedium),
                    )).togetherWith(fadeOut(tween(130)) + scaleOut(targetScale = 0.94f))
                        .using(
                            SizeTransform(clip = false) { _, _ ->
                                spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMedium)
                            },
                        )
                },
                contentAlignment = Alignment.Center,
                label = "muteLabel",
            ) { isMuted ->
                Text(
                    if (isMuted) "Tap to unmute" else "Tap to mute",
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    softWrap = false,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
internal fun ActionButton(
    label: String,
    icon: ImageVector,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    colors: ButtonColors = ButtonDefaults.textButtonColors(),
    topCorner: Dp = 24.dp,
    bottomCorner: Dp = 24.dp,
    pressedTopCorner: Dp = 16.dp,
    pressedBottomCorner: Dp = 16.dp,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val pressed by interactionSource.collectIsPressedAsState()
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.95f else 1f,
        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
        label = "actionButtonScale",
    )
    val topCornerRadius by animateDpAsState(
        targetValue = if (pressed) pressedTopCorner else topCorner,
        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
        label = "actionButtonTopCorner",
    )
    val bottomCornerRadius by animateDpAsState(
        targetValue = if (pressed) pressedBottomCorner else bottomCorner,
        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
        label = "actionButtonBottomCorner",
    )
    val colorSpec = remember { tween<Color>(220) }
    val containerColor by animateColorAsState(colors.containerColor, colorSpec, label = "actionBtnBg")
    val contentColor by animateColorAsState(colors.contentColor, colorSpec, label = "actionBtnFg")
    val disabledContainerColor by animateColorAsState(colors.disabledContainerColor, colorSpec, label = "actionBtnDisBg")
    val disabledContentColor by animateColorAsState(colors.disabledContentColor, colorSpec, label = "actionBtnDisFg")
    val animatedColors = ButtonDefaults.buttonColors(
        containerColor = containerColor,
        contentColor = contentColor,
        disabledContainerColor = disabledContainerColor,
        disabledContentColor = disabledContentColor,
    )
    Button(
        onClick = onClick,
        modifier = modifier
            .heightIn(min = 48.dp)
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
            },
        shape = RoundedCornerShape(
            topStart = topCornerRadius,
            topEnd = topCornerRadius,
            bottomStart = bottomCornerRadius,
            bottomEnd = bottomCornerRadius,
        ),
        colors = animatedColors,
        interactionSource = interactionSource,
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 9.dp),
    ) {
        Row(
            modifier = Modifier.animateContentSize(
                spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMedium),
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            AnimatedContent(
                targetState = icon,
                transitionSpec = {
                    (fadeIn(tween(180)) + scaleIn(
                        initialScale = 0.78f,
                        animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
                    )).togetherWith(fadeOut(tween(120)) + scaleOut(targetScale = 0.78f))
                        .using(SizeTransform(clip = false))
                },
                contentAlignment = Alignment.Center,
                label = "actionButtonIcon",
            ) { currentIcon ->
                Icon(currentIcon, null, Modifier.size(18.dp))
            }
            Spacer(Modifier.width(8.dp))
            AnimatedContent(
                targetState = label,
                transitionSpec = {
                    (fadeIn(tween(200)) + scaleIn(
                        initialScale = 0.94f,
                        animationSpec = spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMedium),
                    )).togetherWith(fadeOut(tween(130)) + scaleOut(targetScale = 0.94f))
                        .using(
                            SizeTransform(clip = false) { _, _ ->
                                spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMedium)
                            },
                        )
                },
                contentAlignment = Alignment.Center,
                label = "actionButtonLabel",
            ) { currentLabel ->
                Text(
                    currentLabel,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    softWrap = false,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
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
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    var closing by remember { mutableStateOf(false) }
    fun closeWith(action: () -> Unit) {
        if (closing) return
        closing = true
        scope.launch {
            try {
                sheetState.hide()
            } finally {
                action()
            }
        }
    }
    ModalBottomSheet(onDismissRequest = { if (!closing) dismiss() }, containerColor = MaterialTheme.colorScheme.background,
        sheetState = sheetState) {
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 18.dp).verticalScroll(rememberScrollState())) {
            Text(title, Modifier.fillMaxWidth().padding(bottom = 18.dp),
                textAlign = TextAlign.Center, style = MaterialTheme.typography.titleLarge)
            RowGroup {
                items.forEach { item ->
                    SettingsRow(icon(item), item, null, { closeWith { choose(item) } }) {
                        if (item == selected) Icon(Icons.Outlined.Check, "Selected", tint = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun VisualizationSheet(
    selected: String,
    dismiss: () -> Unit,
    choose: (String) -> Unit,
) {
    val styles = listOf(
        "Bars" to Icons.Outlined.GraphicEq,
        "Dots" to Icons.Outlined.Grain,
        "Ribbon" to Icons.Outlined.Waves,
        "Equalizer" to Icons.Outlined.Equalizer,
        "Horizon" to Icons.Outlined.Timeline,
        "Pulse" to Icons.Outlined.RadioButtonChecked,
    )
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    var closing by remember { mutableStateOf(false) }
    fun closeWith(action: () -> Unit) {
        if (closing) return
        closing = true
        scope.launch {
            try {
                sheetState.hide()
            } finally {
                action()
            }
        }
    }
    ModalBottomSheet(
        onDismissRequest = { if (!closing) dismiss() },
        containerColor = MaterialTheme.colorScheme.background,
        sheetState = sheetState,
    ) {
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 18.dp).verticalScroll(rememberScrollState())) {
            Text(
                "Visualization",
                Modifier.fillMaxWidth().padding(bottom = 18.dp),
                textAlign = TextAlign.Center,
                style = MaterialTheme.typography.titleLarge,
            )
            RowGroup {
                styles.forEach { (style, icon) ->
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .background(MaterialTheme.colorScheme.surface)
                            .clickable { closeWith { choose(style) } }
                            .padding(horizontal = 14.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Row(
                            Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Icon(icon, null, Modifier.size(21.dp))
                            Text(style, Modifier.weight(1f))
                            if (style == selected) {
                                Icon(Icons.Outlined.Check, "Selected", tint = MaterialTheme.colorScheme.primary)
                            }
                        }
                        SampleWaveformCanvas(style, Modifier.fillMaxWidth().height(52.dp))
                    }
                }
            }
        }
    }
}

private fun themeSummary(themeMode: String, oled: Boolean): String {
    val label = when (themeMode) {
        "light" -> "Light"
        "dark" -> "Dark"
        else -> "System"
    }
    return if (oled && themeMode != "light") "$label · OLED" else label
}

@Composable
private fun AppThemeContent(
    themeMode: String,
    onThemeChange: (String) -> Unit,
    oled: Boolean,
    onOledChange: (Boolean) -> Unit,
) {
    val options = listOf(
        Triple("system", "System", Icons.Outlined.BrightnessAuto),
        Triple("light", "Light", Icons.Outlined.LightMode),
        Triple("dark", "Dark", Icons.Outlined.DarkMode),
    )
    Column(Modifier.pageScroll().padding(bottom = 24.dp)) {
        Section("Theme") {
            options.forEach { (value, label, icon) ->
                SettingsRow(icon, label, null, { onThemeChange(value) }) {
                    if (themeMode == value) {
                        Icon(Icons.Outlined.Check, "Selected", tint = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        }
        Section("Dark mode") {
            SettingsRow(
                Icons.Outlined.Contrast,
                "OLED background",
                "Use a pure black background in dark theme.",
                { onOledChange(!oled) },
            ) {
                Switch(
                    oled,
                    onOledChange,
                    Modifier.semantics { contentDescription = "OLED background" },
                    thumbContent = {
                        Icon(if (oled) Icons.Outlined.Check else Icons.Outlined.Close, null, Modifier.size(14.dp))
                    },
                )
            }
        }
    }
}

@Composable
private fun SettingsContent(
    prefs: android.content.SharedPreferences,
    keep: Boolean,
    keepChanged: (Boolean) -> Unit,
    autoHost: Boolean,
    autoHostChanged: (Boolean) -> Unit,
    onForgetPeers: () -> Unit,
    open: (String) -> Unit,
    armed: Boolean,
    profile: String,
    visualization: String,
    setVisualization: (String) -> Unit,
    themeMode: String,
    oled: Boolean,
    appVersion: String,
    autoUpdate: Boolean,
    autoUpdateChanged: (Boolean) -> Unit,
    updateStatus: String,
    checkForUpdates: () -> Unit,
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
            SettingsRow(Icons.Outlined.MicNone, "Mono capture", "Capture one channel and play it through both sides.") {
                Switch(mono, { mono = it; prefs.edit().putBoolean("mono", it).apply() },
                    Modifier.semantics { contentDescription = "Mono capture" },
                    thumbContent = { Icon(if (mono) Icons.Outlined.Check else Icons.Outlined.Close, null, Modifier.size(14.dp)) })
            }
            SettingsRow(Icons.Outlined.Info, "Technical details", null, { open("Technical details") }) {
                Icon(Icons.Outlined.ChevronRight, null)
            }
        }
        Section("Display") {
            SettingsRow(Icons.Outlined.Palette, "App theme", themeSummary(themeMode, oled), { open("App theme") }) {
                Icon(Icons.Outlined.ChevronRight, null)
            }
            SettingsRow(Icons.Outlined.GraphicEq, "Visualization", visualization, { visualMenu = true }) {
                Icon(Icons.Outlined.ChevronRight, null)
            }
            if (visualMenu) VisualizationSheet(visualization, { visualMenu = false }) {
                setVisualization(it)
                visualMenu = false
            }
            SettingsRow(Icons.Outlined.Smartphone, "Keep Screen On", "Keep the display awake while hosting.") {
                Switch(keep, { keepChanged(it); prefs.edit().putBoolean("keep", it).apply() },
                    Modifier.semantics { contentDescription = "Keep Screen On" },
                    thumbContent = { Icon(if (keep) Icons.Outlined.Check else Icons.Outlined.Close, null, Modifier.size(14.dp)) })
            }
            SettingsRow(Icons.Outlined.Wifi, "Auto-start hosting", "Start hosting on launch when paired computers exist.") {
                Switch(autoHost, autoHostChanged,
                    Modifier.semantics { contentDescription = "Auto-start hosting" },
                    thumbContent = { Icon(if (autoHost) Icons.Outlined.Check else Icons.Outlined.Close, null, Modifier.size(14.dp)) })
            }
        }
        Section("Paired devices") {
            SettingsRow(Icons.Outlined.LinkOff, "Forget paired computers", null, { forget = true }) {
                Icon(Icons.Outlined.DeleteOutline, null, tint = MaterialTheme.colorScheme.error)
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
            SettingsRow(Icons.Outlined.Language, "Website", "theonlyasdk.github.io",
                { openLink("https://theonlyasdk.github.io/") }) {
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
            SettingsRow(Icons.Outlined.SystemUpdate, "Check for updates",
                updateStatus.ifBlank { "Check GitHub releases" }, checkForUpdates) {
                Icon(Icons.Outlined.ChevronRight, null)
            }
            SettingsRow(Icons.Outlined.Update, "Auto-check for updates", "Check for new releases on launch.") {
                Switch(autoUpdate, autoUpdateChanged,
                    Modifier.semantics { contentDescription = "Auto-check for updates" },
                    thumbContent = { Icon(if (autoUpdate) Icons.Outlined.Check else Icons.Outlined.Close, null, Modifier.size(14.dp)) })
            }
            SettingsRow(Icons.Outlined.Info, "Version", appVersion) {}
        }
    }
    if (forget) AlertDialog({ forget = false }, title = { Text("Forget paired computers?") },
        text = { Text("Each computer will need a new pairing code.") },
        confirmButton = {
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ActionButton("Forget all", Icons.Outlined.LinkOff, {
                    context.getSharedPreferences("peers", Context.MODE_PRIVATE).edit().clear().apply()
                    onForgetPeers()
                    forget = false
                }, Modifier.fillMaxWidth(), ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error,
                    contentColor = MaterialTheme.colorScheme.onError))
                ActionButton("Cancel", Icons.Outlined.Close, { forget = false }, Modifier.fillMaxWidth())
            }
        })
}

@Composable
private fun TechnicalDetailsContent(state: HostState, inputId: Int, appVersion: String) {
    val audio = LocalContext.current.getSystemService(AudioManager::class.java)
    var device by remember(audio, inputId) { mutableStateOf(audio.inputDevice(inputId)) }
    DisposableEffect(audio, inputId) {
        val callback = object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) {
                device = audio.inputDevice(inputId)
            }
            override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) {
                device = audio.inputDevice(inputId)
            }
        }
        audio.registerAudioDeviceCallback(callback, null)
        onDispose { audio.unregisterAudioDeviceCallback(callback) }
    }

    val format = state.format
    val raw = audio.getProperty(AudioManager.PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED) == "true"
    Column(Modifier.pageScroll().padding(bottom = 24.dp)) {
        Section("App") {
            SettingsRow(Icons.Outlined.Info, "Phone version", "v$appVersion") {}
            if (state.stage == "Connected" || state.stage == "Streaming") {
                SettingsRow(Icons.Outlined.Computer, "Desktop version",
                    if (state.peerVersion.isNotBlank()) "v${state.peerVersion}" else "Older version") {}
            }
        }
        Section("Active stream") {
            if (format == null) {
                SettingsRow(Icons.Outlined.GraphicEq, "Active PCM format", "Connect to see the active PCM format.") {}
            } else {
                SettingsRow(Icons.Outlined.GraphicEq, "Stream format",
                    "${format.optString("source")} · ${formatSummary(format)}") {}
                SettingsRow(Icons.Outlined.Tune, "Device format",
                    "${format.optString("device_rate", "unknown")} Hz · ${format.optString("device_encoding", "unknown")} · ${format.optString("device_channels", "unknown")} ch") {}
                SettingsRow(Icons.Outlined.MicNone, "Audio route",
                    format.optString("route").ifBlank { "Unknown" }) {}
                SettingsRow(Icons.Outlined.AutoAwesome, "Effects",
                    format.optString("effects").ifBlank { "None reported" }) {}
                SettingsRow(Icons.Outlined.Speed, "Connection latency",
                    state.rttMs?.let { "$it ms" } ?: "Measuring") {}
            }
        }
        Section("Audio hardware") {
            SettingsRow(Icons.Outlined.Sensors, "Raw audio source",
                if (raw) "Available" else "Unavailable") {}
            val input = device
            if (input == null) {
                SettingsRow(Icons.Outlined.MicOff, "Microphone", "Unavailable") {}
            } else {
                val rates = input.sampleRates.distinct().sorted().joinToString(", ") {
                    java.text.DecimalFormat("0.###").format(it / 1000.0)
                }
                val encodings = input.encodings.asList().mapNotNull {
                    when (it) {
                        AudioFormat.ENCODING_PCM_8BIT -> "8-bit"
                        AudioFormat.ENCODING_PCM_16BIT -> "16-bit"
                        AudioFormat.ENCODING_PCM_24BIT_PACKED -> "24-bit"
                        AudioFormat.ENCODING_PCM_32BIT -> "32-bit"
                        AudioFormat.ENCODING_PCM_FLOAT -> "32-bit float"
                        else -> null
                    }
                }.distinct().joinToString(", ")
                val channels = input.channelCounts.distinct().sorted().joinToString(", ") {
                    when (it) {
                        1 -> "Mono"
                        2 -> "Stereo"
                        else -> "$it ch"
                    }
                }
                val name = if (input.type == AudioDeviceInfo.TYPE_BUILTIN_MIC) "Built-in microphone" else "Microphone"
                SettingsRow(Icons.Outlined.MicNone, name, input.productName.toString()) {}
                SettingsRow(Icons.Outlined.GraphicEq, "Sample rates",
                    if (rates.isEmpty()) "Unspecified" else "$rates kHz") {}
                SettingsRow(Icons.Outlined.Tune, "PCM depth",
                    encodings.ifBlank { "Unspecified" }) {}
                SettingsRow(Icons.Outlined.SurroundSound, "Channels",
                    channels.ifBlank { "Unspecified" }) {}
            }
        }
    }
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
