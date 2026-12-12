package com.asdk.voxtether

import android.content.ContentProvider
import android.content.ContentValues
import android.database.MatrixCursor
import android.net.Uri
import android.os.Binder

internal const val USB_DEBUG = "USB debugging"

// Only an authorized adb shell can request the temporary code. The normal
// certificate check and first-pair approval still happen over the TLS link.
class UsbPairingProvider : ContentProvider() {
    override fun onCreate() = true
    override fun query(uri: Uri, projection: Array<out String>?, selection: String?,
                       selectionArgs: Array<out String>?, sortOrder: String?): MatrixCursor {
        check(Binder.getCallingUid() == 2000 && uri.path == "/pair")
        val host = HostService.state.value
        return MatrixCursor(arrayOf("address", "code")).apply {
            if (host.mode == "USB" && host.stage == "Searching" && host.address != "USB accessory" &&
                host.code.isNotEmpty() && host.pairing.isEmpty()) {
                addRow(arrayOf(if (host.address == USB_DEBUG) "adb" else host.address, host.code))
            }
        }
    }
    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
}
