package com.asdk.voxtether

import android.net.InetAddresses
import android.util.Base64
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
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
    suspend fun send(): Boolean = withContext(Dispatchers.IO) {
        val host = withTimeoutOrNull(6000) {
            HostService.state.first { it.mode == "Wi-Fi" && it.code.isNotEmpty() }
        } ?: return@withContext false
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(key, "AES"))
        val packet = cipher.iv + cipher.doFinal(Base64.decode(host.code, Base64.URL_SAFE))
        DatagramSocket(0, InetAddresses.parseNumericAddress(host.address.substringBefore(':'))).use { socket ->
            repeat(12) {
                val current = HostService.state.value
                if (current.pairing.isNotBlank() || current.client.isNotBlank()) return@withContext true
                if (current.code != host.code) return@withContext false
                for (ip in destinations) {
                    try { socket.send(DatagramPacket(packet, packet.size, ip, port)) }
                    catch (_: java.io.IOException) { /* Try the other desktop adapters. */ }
                }
                delay(500)
            }
        }
        false
    }
}
