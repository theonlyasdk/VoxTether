package com.asdk.voxtether

import android.content.Context
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.ParcelFileDescriptor
import java.net.InetAddress
import java.net.Socket
import kotlin.concurrent.thread

internal fun Context.voxAccessory(): UsbAccessory? =
    getSystemService(UsbManager::class.java).accessoryList?.firstOrNull { accessory ->
        accessory.manufacturer == "ASDK" && accessory.model == "VoxTether"
    }

internal fun Context.hasAccessoryAccess(accessory: UsbAccessory): Boolean =
    getSystemService(UsbManager::class.java).hasPermission(accessory)

internal class AccessoryRelay(context: Context, accessory: UsbAccessory, address: InetAddress, port: Int) : AutoCloseable {
    private val usb = context.getSystemService(UsbManager::class.java)
    private val handle = checkNotNull(usb.openAccessory(accessory)) { "Allow USB accessory access on the phone" }
    private val input = ParcelFileDescriptor.AutoCloseInputStream(ParcelFileDescriptor.dup(handle.fileDescriptor))
    private val output = ParcelFileDescriptor.AutoCloseOutputStream(ParcelFileDescriptor.dup(handle.fileDescriptor))
    private val socket = Socket(address, port).apply { tcpNoDelay = true }

    internal fun start() {
        // Read complete accessory transfers before writing the byte stream to the socket.
        thread(isDaemon = true, name = "voxtether-accessory-read") {
            try {
                val buffer = ByteArray(16384)
                val destination = socket.getOutputStream()
                while (!socket.isClosed) {
                    val count = input.read(buffer)
                    if (count <= 0) break
                    destination.write(buffer, 0, count)
                }
            } catch (_: Exception) {
            } finally {
                close()
            }
        }
        thread(isDaemon = true, name = "voxtether-accessory-write") {
            try {
                val source = socket.getInputStream()
                val buffer = ByteArray(16384)
                while (!socket.isClosed) {
                    val count = source.read(buffer)
                    if (count <= 0) break
                    output.write(buffer, 0, count)
                }
            } catch (_: Exception) {
            } finally {
                close()
            }
        }
    }

    override fun close() {
        runCatching { socket.close() }
        runCatching { input.close() }
        runCatching { output.close() }
        runCatching { handle.close() }
    }
}
