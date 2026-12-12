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
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Socket
import java.net.SocketTimeoutException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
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
    val rttMs: Int? = null,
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
    }

    private val approval = ArrayBlockingQueue<Boolean>(1)
    private val random = SecureRandom()
    @Volatile private var running = false
    @Volatile private var listener: SSLServerSocket? = null
    @Volatile private var client: SSLSocket? = null
    @Volatile private var accessoryRelay: AccessoryRelay? = null
    @Volatile private var wakeLock: PowerManager.WakeLock? = null
    private var worker: Thread? = null
    private var registered: NsdManager.RegistrationListener? = null
    private val prefs by lazy { getSharedPreferences("settings", Context.MODE_PRIVATE) }
    private val peers by lazy { getSharedPreferences("peers", Context.MODE_PRIVATE) }

    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            STOP -> stopSelf()
            APPROVE -> approval.offer(true)
            DECLINE -> approval.offer(false)
            DISCONNECT -> runCatching { client?.close() }
            else -> if (!running && intent != null) {
                getSystemService(NotificationManager::class.java).createNotificationChannel(
                    NotificationChannel(CHANNEL, "Microphone hosting", NotificationManager.IMPORTANCE_LOW))
                startForeground(1, notification("Waiting for a paired desktop"), ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
                val mode = intent.getStringExtra("mode") ?: "Wi-Fi"
                state.value = HostState(stage = "Searching", mode = mode)
                running = true
                worker = thread(name = "voxtether-host") { host(mode) }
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

    private fun host(mode: String) {
        try {
            val (tls, pin) = identity()
            var secret = ByteArray(16).also(random::nextBytes)
            while (running) {
                val address = address(mode)
                if (address == null) {
                    state.update { it.copy(address = "", code = "", problem = if (mode == "USB")
                        "Connect a data cable and enable USB tethering." else "Connect this phone to Wi-Fi.") }
                    Thread.sleep(900)
                    continue
                }
                val server = tls.serverSocketFactory.createServerSocket() as SSLServerSocket
                listener = server
                server.reuseAddress = true
                server.enabledProtocols = arrayOf("TLSv1.3")
                server.soTimeout = 900
                server.bind(InetSocketAddress(address, PORT))
                if (mode == "Wi-Fi") advertise()
                try {
                    while (running && address(mode) == address) {
                        state.value = HostState("Searching", mode, if (address.isLoopbackAddress) (if (voxAccessory() == null) USB_DEBUG else "USB accessory") else "${address.hostAddress}:$PORT",
                            encode(pin + secret))
                        if (address.isLoopbackAddress && voxAccessory() != null && accessoryRelay == null) {
                            val accessory = voxAccessory() ?: break
                            accessoryRelay = AccessoryRelay(this, accessory, address, PORT).also { it.start() }
                        }
                        val socket = try { server.accept() as SSLSocket } catch (_: SocketTimeoutException) { continue }
                        client = socket
                        try {
                            secret = serve(socket, secret)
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
                state.value = HostState("Error", mode, problem = error.message ?: "Hosting stopped")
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
        if (mode == "Wi-Fi") {
            val connectivity = getSystemService(ConnectivityManager::class.java)
            return connectivity.allNetworks.asSequence()
                .filter { connectivity.getNetworkCapabilities(it)?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true }
                .mapNotNull { connectivity.getLinkProperties(it) }
                .flatMap { it.linkAddresses.asSequence() }
                .mapNotNull { it.address as? Inet4Address }.firstOrNull()
        }
        val tether = NetworkInterface.getNetworkInterfaces().toList().asSequence()
            .filter { it.name.matches(Regex("(usb|rndis|ncm)\\d+")) && it.isUp }
            .flatMap { it.inetAddresses.toList().asSequence() }.filterIsInstance<Inet4Address>().firstOrNull()
        if (tether != null) return tether
        // Android hides ADB_ENABLED from ordinary apps. Listen only on loopback
        // until a tether interface appears. ADB itself enforces authorization.
        if (voxAccessory()?.let(::hasAccessoryAccess) == false) return null
        return java.net.InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1)) as Inet4Address
    }

    private fun advertise() {
        val registration = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {}
            override fun onRegistrationFailed(info: NsdServiceInfo, code: Int) {}
            override fun onServiceUnregistered(info: NsdServiceInfo) {}
            override fun onUnregistrationFailed(info: NsdServiceInfo, code: Int) {}
        }
        getSystemService(NsdManager::class.java).registerService(NsdServiceInfo().apply {
            serviceName = "VoxTether · ${Build.MODEL.take(28)}"
            serviceType = "_voxtether._tcp."
            port = PORT
        }, NsdManager.PROTOCOL_DNS_SD, registration)
        registered = registration
    }

    private fun unregister() {
        registered?.let { runCatching { getSystemService(NsdManager::class.java).unregisterService(it) } }
        registered = null
    }

    private fun serve(socket: SSLSocket, secret: ByteArray): ByteArray {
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
        val supplied = Base64.decode(auth.optString("proof"), Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
        val existing = peers.getString(id, null)?.let { Base64.decode(it, Base64.URL_SAFE) }
        var nextSecret = secret
        if (auth.optBoolean("pair")) {
            check(MessageDigest.isEqual(secret, supplied))
            approval.clear()
            state.update { it.copy(pairing = label) }
            val accepted = approval.poll(30, TimeUnit.SECONDS) == true && running
            state.update { it.copy(pairing = "") }
            if (!accepted) {
                output.control(JSONObject().put("error", "Pairing was declined or timed out"))
                return secret
            }
            val token = ByteArray(32).also(random::nextBytes)
            check(peers.edit().putString(id, encode(token)).commit())
            nextSecret = ByteArray(16).also(random::nextBytes)
            output.control(JSONObject().put("token", encode(token)))
        } else {
            check(existing != null && MessageDigest.isEqual(existing, supplied))
            output.control(JSONObject().put("accepted", true))
        }
        state.update { it.copy(stage = "Connected", client = label, code = "") }
        val lock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "VoxTether:Streaming")
        wakeLock = lock
        lock.acquire()
        val probe = AtomicLong(-1L)
        val styleReply = java.util.concurrent.atomic.AtomicReference<String?>(null)
        val reader = thread(name = "voxtether-control", isDaemon = true) {
            try {
                while (running && !socket.isClosed) {
                    val message = input.control()
                    // Desktop echoes the selected style. A pending local edit wins
                    // until acknowledged, including edits made while disconnected.
                    val style = message.optString("visualization")
                    if (style == "Bars" || style == "Dots" || style == "Ribbon") {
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
                output.control(JSONObject().put("format", capture.info))
                state.update {
                    it.copy(stage = "Streaming", format = capture.info, routedInputId = capture.record.routedDevice?.id)
                }
                getSystemService(NotificationManager::class.java).notify(1, notification("Streaming to $label"))
                val blockBytes = (capture.rate / 100) * capture.frameBytes
                val bytes = ByteArray(blockBytes)
                val buffer = ByteBuffer.allocateDirect(blockBytes).order(ByteOrder.LITTLE_ENDIAN)
                var frame = 0L
                var peak = 0f
                var waveFrames = 0
                val peaks = FloatArray(52)
                var head = 0
                var lastStatus = 0L
                var lastFormat = capture.info.toString()
                while (running && !socket.isClosed) {
                    buffer.clear()
                    val count = capture.record.read(buffer, blockBytes, AudioRecord.READ_BLOCKING)
                    check(count > 0 && count % capture.frameBytes == 0) { "Microphone read failed ($count)" }
                    buffer.position(0)
                    buffer.get(bytes, 0, count)
                    val now = SystemClock.elapsedRealtimeNanos()
                    // Bin by captured frames, independent of scheduler and network jitter.
                    waveFrames += count / capture.frameBytes
                    peak = maxOf(peak, capture.level(bytes, count))
                    if (waveFrames >= 3 * (capture.rate / 100)) {
                        peaks[head] = peak
                        head = (head + 1) % peaks.size
                        if (waveform.subscriptionCount.value > 0) {
                            // Match estimated one-way transit plus half a desktop UI
                            // refresh. Only the drawing is delayed, never the PCM.
                            val estimatedMs = (state.value.rttMs ?: 0) / 2 + 15
                            val lag = ((estimatedMs + 15) / 30).coerceIn(0, 4)
                            waveform.value = FloatArray(48) { peaks[(head + 4 - lag + it) % peaks.size] }
                        }
                        peak = 0f
                        waveFrames = 0
                    }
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
            if (!socket.isClosed && running) runCatching {
                output.control(JSONObject().put("error", error.message ?: "Capture stopped"))
            }
        } finally {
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
