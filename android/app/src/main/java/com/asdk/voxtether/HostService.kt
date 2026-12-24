package com.asdk.voxtether

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioManager
import android.media.AudioRecord
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509ExtendedKeyManager
import java.security.Principal
import java.security.PrivateKey
import java.security.cert.X509Certificate
import kotlin.concurrent.thread

private const val PORT = 41873
private const val CHANNEL = "microphone"
private const val ALIAS = "VoxTether TLS identity v1"

internal data class HostState(
    val stage: String = "Idle",
    val mode: String = "Wi-Fi",
    val address: String = "",
    val code: String = "",
    val pairing: String = "",
    val client: String = "",
    val format: JSONObject? = null,
    val routedInputId: Int? = null,
    val pcStatus: String = "",
    val muted: Boolean = false,
    val rttMs: Int? = null,
    val peerVersion: String = "",
    val versionMismatch: Boolean = false,
    val problem: String = "",
)

class HostService : Service() {
    companion object {
        internal val waveform = MutableStateFlow(FloatArray(48))
        internal val state = MutableStateFlow(HostState())
        internal const val STOP = "stop"
        internal const val APPROVE = "approve"
        internal const val DECLINE = "decline"
        internal const val DISCONNECT = "disconnect"
        internal const val MUTE = "mute"
        internal const val UNMUTE = "unmute"
        private val qrAutoApprove = AtomicReference<Pair<String, Long>?>(null)

        internal fun allowQrAutoApprove(code: String) {
            qrAutoApprove.set(code to (SystemClock.elapsedRealtime() + 30_000L))
        }

        internal fun clearQrAutoApprove() {
            qrAutoApprove.set(null)
        }
    }

    private val approval = ArrayBlockingQueue<Boolean>(1)
    private val random = SecureRandom()
    private val disconnectRequested = AtomicBoolean(false)
    @Volatile private var muted = false
    @Volatile private var running = false
    @Volatile private var activeMode = "Wi-Fi"
    @Volatile private var listener: SSLServerSocket? = null
    @Volatile private var client: SSLSocket? = null
    @Volatile private var accessoryRelay: AccessoryRelay? = null
    @Volatile private var wakeLock: PowerManager.WakeLock? = null
    private var worker: Thread? = null
    @Volatile private var registered: NsdManager.RegistrationListener? = null
    private val prefs by lazy { getSharedPreferences("settings", Context.MODE_PRIVATE) }
    private val peers by lazy { getSharedPreferences("peers", Context.MODE_PRIVATE) }

    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            STOP -> {
                running = false
                muted = false
                clearQrAutoApprove()
                approval.offer(false)
                disconnectRequested.set(true)
                state.update { it.copy(muted = false) }
                if (client == null) {
                    stopSelf()
                } else {
                    thread(name = "voxtether-stop", isDaemon = true) {
                        runCatching { worker?.join(350) }
                        runCatching { client?.close() }
                        stopSelf()
                    }
                }
            }
            APPROVE -> approval.offer(true)
            DECLINE -> approval.offer(false)
            DISCONNECT -> {
                muted = false
                disconnectRequested.set(true)
                approval.offer(false)
                state.update { it.copy(muted = false) }
                if (state.value.format == null) runCatching { client?.close() }
            }
            MUTE -> {
                muted = true
                state.update { it.copy(muted = true) }
            }
            UNMUTE -> {
                muted = false
                state.update { it.copy(muted = false) }
            }
            else -> if (intent != null) {
                val mode = intent.getStringExtra("mode") ?: "Wi-Fi"
                if (!running) {
                    getSystemService(NotificationManager::class.java).createNotificationChannel(
                        NotificationChannel(CHANNEL, "Microphone hosting", NotificationManager.IMPORTANCE_LOW))
                    startForeground(1, notification("Waiting for a paired desktop"), ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
                    activeMode = mode
                    state.value = HostState(stage = "Searching", mode = mode)
                    running = true
                    worker = thread(name = "voxtether-host") { host() }
                } else if (mode != activeMode && client == null) {
                    activeMode = mode
                    clearQrAutoApprove()
                    state.update { it.copy(mode = mode, address = "", code = "", problem = "") }
                    runCatching { listener?.close() }
                }
            }
        }
        return START_NOT_STICKY
    }

    private fun notification(description: String): Notification {
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), flags)
        val stop = PendingIntent.getService(this, 1, Intent(this, HostService::class.java).setAction(STOP), flags)
        return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.waveform)
            .setContentTitle("VoxTether").setContentText(description).setContentIntent(open)
            .setOngoing(true).addAction(Notification.Action.Builder(
                android.graphics.drawable.Icon.createWithResource(this, R.drawable.stop), "Stop", stop,
            ).build()).build()
    }

    private fun host() {
        try {
            val (tls, pin) = identity()
            var secret = ByteArray(16).also(random::nextBytes)
            while (running) {
                val mode = activeMode
                val address = address(mode)
                if (address == null) {
                    state.update { it.copy(mode = mode, address = "", code = "", problem = if (mode == "USB")
                        "Connect a data cable and enable USB tethering." else "Connect to Wi-Fi, turn on Hotspot, or enable tethering.") }
                    Thread.sleep(900)
                    continue
                }
                val server = tls.serverSocketFactory.createServerSocket() as SSLServerSocket
                listener = server
                server.reuseAddress = true
                server.enabledProtocols = arrayOf("TLSv1.3")
                server.soTimeout = 900
                val bindAddress = if (address.isLoopbackAddress) address else InetAddress.getByAddress(byteArrayOf(0, 0, 0, 0))
                server.bind(InetSocketAddress(bindAddress, PORT))
                if (mode == "Wi-Fi") advertise()
                try {
                    while (running && activeMode == mode && address(mode) == address) {
                        state.value = HostState("Searching", mode, if (address.isLoopbackAddress) (if (voxAccessory() == null) USB_DEBUG else "USB accessory") else "${address.hostAddress}:$PORT",
                            encode(pin + secret))
                        if (address.isLoopbackAddress && voxAccessory() != null && accessoryRelay == null) {
                            val accessory = voxAccessory() ?: break
                            accessoryRelay = AccessoryRelay(this, accessory, address, PORT).also { it.start() }
                        }
                        val socket = try { server.accept() as SSLSocket } catch (_: SocketTimeoutException) { continue }
                        client = socket
                        try {
                            secret = serve(socket, secret, pin)
                        } catch (error: Exception) {
                            if (running && state.value.stage != "Searching") {
                                state.update { it.copy(problem = error.message ?: "Connection closed") }
                                Thread.sleep(650)
                            }
                        } finally {
                            runCatching { socket.close() }
                            accessoryRelay?.close()
                            accessoryRelay = null
                            client = null
                            if (running) getSystemService(NotificationManager::class.java).notify(1, notification("Looking for clients"))
                        }
                    }
                } finally {
                    accessoryRelay?.close()
                    accessoryRelay = null
                    unregister()
                    server.close()
                    listener = null
                }
            }
        } catch (error: Exception) {
            if (running) {
                state.value = HostState("Error", activeMode, problem = error.message ?: "Hosting stopped")
                stopSelf()
            }
        }
    }

    private fun identity(): Pair<SSLContext, ByteArray> {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        if (!store.containsAlias(ALIAS)) {
            KeyPairGenerator.getInstance("EC", "AndroidKeyStore").apply {
                initialize(KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY)
                    .setDigests(KeyProperties.DIGEST_NONE, KeyProperties.DIGEST_SHA256)
                    .setAlgorithmParameterSpec(java.security.spec.ECGenParameterSpec("secp256r1")).build())
                generateKeyPair()
            }
        }
        val certificate = store.getCertificate(ALIAS) as X509Certificate
        val key = store.getKey(ALIAS, null) as PrivateKey
        val manager = object : X509ExtendedKeyManager() {
            override fun getClientAliases(keyType: String?, issuers: Array<out Principal>?) = null
            override fun chooseClientAlias(keyTypes: Array<out String>?, issuers: Array<out Principal>?, socket: Socket?) = null
            override fun getServerAliases(keyType: String?, issuers: Array<out Principal>?) =
                if (keyType?.startsWith("EC") == true) arrayOf(ALIAS) else null
            override fun chooseServerAlias(keyType: String?, issuers: Array<out Principal>?, socket: Socket?) =
                getServerAliases(keyType, issuers)?.firstOrNull()
            override fun chooseEngineServerAlias(keyType: String?, issuers: Array<out Principal>?, engine: SSLEngine?) =
                getServerAliases(keyType, issuers)?.firstOrNull()
            override fun getCertificateChain(alias: String?) = if (alias == ALIAS) arrayOf(certificate) else null
            override fun getPrivateKey(alias: String?) = if (alias == ALIAS) key else null
        }
        val context = SSLContext.getInstance("TLSv1.3").apply { init(arrayOf(manager), null, random) }
        return context to MessageDigest.getInstance("SHA-256").digest(certificate.encoded)
    }

    private fun address(mode: String): Inet4Address? {
        val local = localIpv4Addresses()
        if (mode == "Wi-Fi") {
            return local.firstOrNull { it.wifi }?.address
                ?: local.firstOrNull { isWifiOrHotspotName(it.name) && it.address.isSiteLocalAddress }?.address
                ?: local.firstOrNull { isWifiOrHotspotName(it.name) }?.address
                ?: local.firstOrNull { it.address.isSiteLocalAddress }?.address
                ?: local.firstOrNull()?.address
        }
        val tether = local.firstOrNull { isUsbTetherName(it.name) && it.address.isSiteLocalAddress }?.address
            ?: local.firstOrNull { isUsbTetherName(it.name) }?.address
        if (tether != null) return tether
        // Android hides ADB_ENABLED from ordinary apps. Listen only on loopback
        // until a tether interface appears. ADB itself enforces authorization.
        if (voxAccessory()?.let(::hasAccessoryAccess) == false) return null
        return InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1)) as Inet4Address
    }

    private fun deviceLabel() = "VoxTether · ${Build.MODEL.take(28)}"

    private fun serviceIdentity(): String {
        prefs.getString("service_id", null)?.takeIf { it.length == 16 }?.let { return it }
        val bytes = ByteArray(8).also(random::nextBytes)
        val generated = bytes.joinToString("") { "%02x".format(it) }
        prefs.edit().putString("service_id", generated).apply()
        return generated
    }

    private fun advertise(retry: Boolean = true) {
        val manager = getSystemService(NsdManager::class.java)
        val registration = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {}
            override fun onRegistrationFailed(info: NsdServiceInfo, code: Int) {
                if (registered === this) registered = null
                if (retry && running) {
                    thread(name = "voxtether-nsd-retry", isDaemon = true) {
                        runCatching { Thread.sleep(800) }
                        if (running && registered == null && state.value.mode == "Wi-Fi") {
                            advertise(retry = false)
                        }
                    }
                }
            }
            override fun onServiceUnregistered(info: NsdServiceInfo) {
                if (registered === this) registered = null
            }
            override fun onUnregistrationFailed(info: NsdServiceInfo, code: Int) {
                if (registered === this) registered = null
            }
        }
        registered = registration
        runCatching {
            manager.registerService(NsdServiceInfo().apply {
                serviceName = deviceLabel()
                serviceType = "_voxtether._tcp."
                port = PORT
                setAttribute("id", serviceIdentity())
            }, NsdManager.PROTOCOL_DNS_SD, registration)
        }.onFailure {
            if (registered === registration) registered = null
        }
    }

    private fun unregister() {
        registered?.let { runCatching { getSystemService(NsdManager::class.java).unregisterService(it) } }
        registered = null
    }

    private fun serve(socket: SSLSocket, secret: ByteArray, pin: ByteArray): ByteArray {
        disconnectRequested.set(false)
        muted = false
        state.update { it.copy(muted = false) }
        socket.soTimeout = 4000
        socket.tcpNoDelay = true
        socket.startHandshake()
        val input = DataInputStream(BufferedInputStream(socket.inputStream))
        val output = DataOutputStream(BufferedOutputStream(socket.outputStream, 16384))
        val auth = input.control()
        check(auth.optInt("version") == 1)
        val id = auth.optString("id")
        check(id.matches(Regex("[a-f0-9]{32}")))
        val label = auth.optString("name").take(80).ifBlank { "Desktop" }
        val localVersion = appVersionName()
        val localProtocolVersion = protocolVersion()
        val peerAppVersion = auth.optString("app_version").trim().take(32)
        val peerProtocolVersion = auth.optInt("protocol_version", 0)
        val versionMismatch = if (peerProtocolVersion > 0) {
            peerProtocolVersion != localProtocolVersion
        } else {
            peerAppVersion != localVersion
        }
        val supplied = Base64.decode(auth.optString("proof"), Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
        val existing = peers.getString(id, null)?.let { Base64.decode(it, Base64.URL_SAFE) }
        var nextSecret = secret
        if (auth.optBoolean("pair")) {
            check(MessageDigest.isEqual(secret, supplied))
            val qrEntry = qrAutoApprove.getAndSet(null)
            val qrApproved = qrEntry != null &&
                SystemClock.elapsedRealtime() <= qrEntry.second &&
                qrEntry.first == encode(pin + secret)
            val accepted = if (qrApproved) {
                true
            } else {
                approval.clear()
                state.update { it.copy(pairing = label) }
                val decision = approval.poll(30, TimeUnit.SECONDS) == true && running
                state.update { it.copy(pairing = "") }
                decision
            }
            if (!accepted) {
                output.control(JSONObject().put("error", "Pairing was declined or timed out"))
                return secret
            }
            val token = ByteArray(32).also(random::nextBytes)
            check(peers.edit().putString(id, encode(token)).commit())
            nextSecret = ByteArray(16).also(random::nextBytes)
            output.control(
                JSONObject()
                    .put("token", encode(token))
                    .put("name", deviceLabel())
                    .put("service", serviceIdentity())
                    .put("app_version", localVersion)
                    .put("protocol_version", localProtocolVersion),
            )
        } else {
            if (existing == null || !MessageDigest.isEqual(existing, supplied)) {
                output.control(JSONObject().put("error", "The phone refused the connection"))
                return nextSecret
            }
            output.control(
                JSONObject()
                    .put("accepted", true)
                    .put("name", deviceLabel())
                    .put("service", serviceIdentity())
                    .put("app_version", localVersion)
                    .put("protocol_version", localProtocolVersion),
            )
        }
        if (disconnectRequested.compareAndSet(true, false) || !running) {
            runCatching { output.control(JSONObject().put("disconnect", true)) }
            return nextSecret
        }
        state.update {
            it.copy(
                stage = "Connected",
                client = label,
                code = "",
                peerVersion = peerAppVersion,
                versionMismatch = versionMismatch,
            )
        }
        val lock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "VoxTether:Streaming")
        wakeLock = lock
        lock.acquire()
        val probe = AtomicLong(-1L)
        val styleReply = java.util.concurrent.atomic.AtomicReference<String?>(null)
        val reader = thread(name = "voxtether-control", isDaemon = true) {
            val waveformSize = waveform.value.size
            val waveformBuffers = arrayOf(FloatArray(waveformSize), FloatArray(waveformSize))
            try {
                while (running && !socket.isClosed) {
                    val message = input.control()
                    if (message.has("peak")) {
                        val processedPeak = message.optDouble("peak", 0.0).toFloat().coerceIn(0f, 1f)
                        val prev = waveform.value
                        // Reuse two buffers so each peak update avoids a new array.
                        val target = if (prev === waveformBuffers[0]) waveformBuffers[1] else waveformBuffers[0]
                        for (index in 0 until target.lastIndex) target[index] = prev[index + 1]
                        target[target.lastIndex] = processedPeak
                        waveform.value = target
                        continue
                    }
                    // Desktop echoes the selected style. A pending local edit wins
                    // until acknowledged, including edits made while disconnected.
                    val style = message.optString("visualization")
                    if (style in setOf("Bars", "Dots", "Ribbon", "Equalizer", "Horizon", "Pulse")) {
                        val local = prefs.getString("visualization", "Bars")
                        val pending = prefs.getBoolean("stylePending", false)
                        if (pending && local != style) {
                            styleReply.set(local)
                        } else if (local != style || pending) {
                            prefs.edit().putString("visualization", style).putBoolean("stylePending", false).apply()
                        }
                    }
                    probe.set(message.optLong("ping", -1L))
                    state.update { it.copy(pcStatus = message.optString("status").take(40),
                        rttMs = message.optInt("rtt_ms", -1).takeIf { value -> value in 0..5000 }) }
                    if (!peers.contains(id)) break
                }
            } catch (_: Exception) {
            } finally {
                runCatching { socket.close() }
            }
        }
        try {
            val manager = getSystemService(AudioManager::class.java)
            openCapture(manager, prefs.getString("profile", "Maximum")!!,
                prefs.getBoolean("mono", false), prefs.getInt("microphone", 0)).use { capture ->
                if (disconnectRequested.compareAndSet(true, false) || !running) {
                    runCatching { output.control(JSONObject().put("disconnect", true)) }
                    return@use
                }
                output.control(JSONObject().put("format", capture.info))
                state.update {
                    it.copy(stage = "Streaming", format = capture.info, routedInputId = capture.record.routedDevice?.id)
                }
                getSystemService(NotificationManager::class.java).notify(1, notification("Streaming to $label"))
                val blockBytes = (capture.rate / 100) * capture.frameBytes
                val bytes = ByteArray(blockBytes)
                var frame = 0L
                var lastStatus = 0L
                var lastFormat = capture.info.toString()
                while (running && !socket.isClosed) {
                    if (disconnectRequested.compareAndSet(true, false)) {
                        runCatching { output.control(JSONObject().put("disconnect", true)) }
                        break
                    }
                    val count = capture.record.read(bytes, 0, blockBytes, AudioRecord.READ_BLOCKING)
                    if (disconnectRequested.compareAndSet(true, false) || !running) {
                        runCatching { output.control(JSONObject().put("disconnect", true)) }
                        break
                    }
                    check(count > 0 && count % capture.frameBytes == 0) { "Microphone read failed ($count)" }
                    if (muted) bytes.fill(0, 0, count)
                    val now = SystemClock.elapsedRealtimeNanos()
                    val ping = probe.getAndSet(-1L)
                    if (ping >= 0) {
                        val reply = JSONObject().put("pong", ping)
                        styleReply.getAndSet(null)?.let { reply.put("visualization", it) }
                        output.control(reply)
                    }
                    if (now - lastStatus > 120_000_000L) {
                        lastStatus = now
                        val active = currentConfiguration(capture.record, manager)
                        check(active?.isClientSilenced != true) { "Android paused microphone access" }
                        val route = capture.record.routedDevice?.productName?.toString()
                        check(route == null || route == capture.info.optString("route")) { "Microphone route changed" }
                        active?.let { capture.updateDeviceDetails(it) }
                        val details = capture.info.toString()
                        if (details != lastFormat) {
                            lastFormat = details
                            output.control(JSONObject().put("details", capture.info))
                        }
                        state.update { it.copy(format = JSONObject(details), routedInputId = capture.record.routedDevice?.id) }
                    }
                    output.writeByte(2)
                    output.writeInt(16 + count)
                    output.writeLong(frame)
                    output.writeLong(now)
                    output.write(bytes, 0, count)
                    output.flush()
                    frame += count / capture.frameBytes
                }
            }
        } catch (error: Exception) {
            if (!socket.isClosed && running && !disconnectRequested.get()) runCatching {
                output.control(JSONObject().put("error", error.message ?: "Capture stopped"))
            }
        } finally {
            muted = false
            state.update { it.copy(muted = false) }
            runCatching { socket.close() }
            waveform.value = FloatArray(waveform.value.size)
            reader.join(100)
            if (lock.isHeld) lock.release()
            wakeLock = null
        }
        return nextSecret
    }

    override fun onDestroy() {
        running = false
        clearQrAutoApprove()
        approval.offer(false)
        runCatching { client?.close() }
        accessoryRelay?.close()
        runCatching { listener?.close() }
        worker?.interrupt()
        if (state.value.stage != "Error") state.value = HostState(mode = state.value.mode)
        super.onDestroy()
    }
}

private fun encode(bytes: ByteArray): String =
    Base64.encodeToString(bytes, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)

private fun DataOutputStream.control(body: JSONObject) {
    val bytes = body.toString().toByteArray(Charsets.UTF_8)
    writeByte(1)
    writeInt(bytes.size)
    write(bytes)
    flush()
}

private fun DataInputStream.control(): JSONObject {
    check(readUnsignedByte() == 1) { "Expected a control message" }
    val count = readInt()
    check(count in 1..4096) { "Invalid message size" }
    return JSONObject(ByteArray(count).also { readFully(it) }.toString(Charsets.UTF_8))
}

internal data class LocalIpv4(
    val name: String,
    val address: Inet4Address,
    val prefixLength: Int,
    val wifi: Boolean,
)

internal fun isUsbTetherName(name: String): Boolean {
    val lower = name.lowercase()
    return lower.startsWith("usb") || lower.startsWith("rndis") ||
        lower.startsWith("ncm") || lower.startsWith("ecm") ||
        lower.startsWith("eth")
}

internal fun isWifiOrHotspotName(name: String): Boolean {
    val lower = name.lowercase()
    return lower.startsWith("wlan") || lower.startsWith("ap") ||
        lower.startsWith("swlan") || lower.startsWith("softap") ||
        lower.startsWith("wifi")
}

internal fun Context.localIpv4Addresses(): List<LocalIpv4> {
    val connectivity = getSystemService(ConnectivityManager::class.java)
    val excludedNames = mutableSetOf<String>()
    val result = mutableListOf<LocalIpv4>()
    val seen = mutableSetOf<Inet4Address>()
    for (network in connectivity.allNetworks) {
        val caps = connectivity.getNetworkCapabilities(network) ?: continue
        val link = connectivity.getLinkProperties(network) ?: continue
        val iface = link.interfaceName
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
            for (la in link.linkAddresses) {
                val addr = la.address as? Inet4Address ?: continue
                if (!addr.isLoopbackAddress && seen.add(addr)) {
                    result.add(LocalIpv4(iface ?: "wlan0", addr, la.prefixLength.coerceIn(8, 32), wifi = true))
                }
            }
        } else if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) ||
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
        ) {
            if (!iface.isNullOrBlank()) excludedNames.add(iface)
        }
    }
    val interfaces = runCatching { NetworkInterface.getNetworkInterfaces()?.toList().orEmpty() }.getOrDefault(emptyList())
    for (net in interfaces) {
        if (!net.isUp || net.isLoopback) continue
        val lower = net.name.lowercase()
        if (net.name in excludedNames ||
            lower.startsWith("rmnet") || lower.startsWith("ccmni") ||
            lower.startsWith("pdp") || lower.startsWith("wwan") ||
            lower.startsWith("clat") || lower.startsWith("v4-") ||
            lower.startsWith("tun") || lower.startsWith("tap") ||
            lower.startsWith("ppp") || lower.startsWith("wg") ||
            lower.startsWith("dummy") || lower.startsWith("sit") ||
            lower.startsWith("ip6") || lower == "lo"
        ) continue
        for (ia in net.interfaceAddresses) {
            val addr = ia.address as? Inet4Address ?: continue
            if (!addr.isLoopbackAddress && (addr.isSiteLocalAddress || addr.isLinkLocalAddress) && seen.add(addr)) {
                result.add(LocalIpv4(net.name, addr, ia.networkPrefixLength.toInt().coerceIn(8, 32), wifi = false))
            }
        }
    }
    return result
}

internal fun Context.hasUsbTether(): Boolean =
    localIpv4Addresses().any { isUsbTetherName(it.name) }
