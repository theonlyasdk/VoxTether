package com.asdk.voxtether

import android.content.Context
import android.net.InetAddresses
import android.util.Base64
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.nio.ByteBuffer
import javax.crypto.Cipher
import javax.crypto.spec.SecretKeySpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.first

internal class QrPairing private constructor(
    private val key: ByteArray, private val port: Int, private val destinations: List<Inet4Address>
) {
    companion object {
        fun parse(text: String): QrPairing {
            val parts = text.split(':')
            require(parts.size == 4 && parts[0] == "VT1" && text.length <= 200)
            val key = Base64.decode(parts[1], Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
            val port = parts[2].toInt()
            val destinations = parts[3].split(',').map {
                val ip = InetAddresses.parseNumericAddress(it) as Inet4Address
                require(ip.isSiteLocalAddress || ip.isLinkLocalAddress)
                ip
            }
            require(key.size == 32 && port in 1024..65535 && destinations.size in 1..6)
            return QrPairing(key, port, destinations)
        }
    }

    // The QR key never crosses the network. Only the scanning desktop can
    // recover the certificate fingerprint and temporary pairing secret.
    suspend fun send(context: Context): Boolean = withContext(Dispatchers.IO) {
        val host = withTimeoutOrNull(6000) {
            HostService.state.first { it.mode == "Wi-Fi" && it.code.isNotEmpty() }
        } ?: return@withContext false
        HostService.allowQrAutoApprove(host.code)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(key, "AES"))
        val packet = cipher.iv + cipher.doFinal(Base64.decode(host.code, Base64.URL_SAFE))
        val localInterfaces = context.localIpv4Addresses().toMutableList()
        val hostIp = runCatching {
            InetAddresses.parseNumericAddress(host.address.substringBefore(':')) as? Inet4Address
        }.getOrNull()
        if (hostIp != null && !hostIp.isLoopbackAddress && localInterfaces.none { it.address == hostIp }) {
            localInterfaces.add(LocalIpv4("host", hostIp, 24, wifi = false))
        }
        repeat(12) {
            val current = HostService.state.value
            if (current.pairing.isNotBlank() || current.client.isNotBlank()) return@withContext true
            if (current.code != host.code) return@withContext false
            for (ip in destinations) {
                val matched = localInterfaces.filter { sameSubnet(it, ip) }
                val sources = matched.ifEmpty { localInterfaces }
                if (sources.isEmpty()) {
                    runCatching {
                        DatagramSocket().use { socket ->
                            socket.send(DatagramPacket(packet, packet.size, ip, port))
                        }
                    }
                } else {
                    for (local in sources) {
                        try {
                            DatagramSocket(0, local.address).use { socket ->
                                socket.send(DatagramPacket(packet, packet.size, ip, port))
                            }
                        } catch (_: java.io.IOException) { /* Try the other adapters. */ }
                    }
                }
            }
            delay(500)
        }
        false
    }
}

private fun sameSubnet(local: LocalIpv4, target: Inet4Address): Boolean {
    val mask = if (local.prefixLength <= 0) 0 else -1 shl (32 - local.prefixLength)
    val a = ByteBuffer.wrap(local.address.address).int
    val b = ByteBuffer.wrap(target.address).int
    return (a and mask) == (b and mask)
}
