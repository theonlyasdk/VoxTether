package com.asdk.voxtether

import android.content.ContentResolver
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LifecycleResumeEffect
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.journeyapps.barcodescanner.BarcodeView
import com.journeyapps.barcodescanner.CameraPreview
import com.journeyapps.barcodescanner.DefaultDecoderFactory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

@Composable
internal fun ScannerDialog(
    allowed: Boolean,
    message: String,
    scanned: (String) -> Unit,
    chooseImage: () -> Unit,
    dismiss: () -> Unit,
) {
    val scheme = MaterialTheme.colorScheme
    AlertDialog(
        onDismissRequest = dismiss,
        icon = { Icon(Icons.Outlined.QrCodeScanner, null, tint = scheme.primary) },
        title = {
            Text(
                "Scan PC QR code",
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth(),
            )
        },
        text = {
            Column(
                Modifier.fillMaxWidth(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Text(
                    "Point your camera at the code under Connection → Wi-Fi in VoxTether on your PC.",
                    textAlign = TextAlign.Center,
                    color = scheme.onSurfaceVariant,
                    modifier = Modifier.fillMaxWidth(),
                )
                if (allowed) {
                    val context = LocalContext.current
                    val view = remember {
                        BarcodeView(context).apply {
                            decoderFactory = DefaultDecoderFactory(listOf(BarcodeFormat.QR_CODE))
                            addStateListener(object : CameraPreview.StateListener {
                                override fun previewSized() = Unit
                                override fun previewStarted() {
                                    @Suppress("DEPRECATION")
                                    changeCameraParameters { params ->
                                        runCatching {
                                            if (params.isZoomSupported && params.maxZoom > 0) {
                                                val ratios = params.zoomRatios
                                                val targetZoom = if (!ratios.isNullOrEmpty()) {
                                                    val idx = ratios.indexOfFirst { it >= 160 }
                                                    (if (idx >= 0) idx else params.maxZoom).coerceIn(0, params.maxZoom)
                                                } else {
                                                    (params.maxZoom * 0.25f).roundToInt().coerceIn(1, params.maxZoom)
                                                }
                                                params.zoom = targetZoom
                                            }
                                        }
                                        params
                                    }
                                }
                                override fun previewStopped() = Unit
                                override fun cameraError(error: Exception?) = Unit
                                override fun cameraClosed() = Unit
                            })
                        }
                    }
                    AndroidView(
                        { view },
                        Modifier
                            .fillMaxWidth()
                            .aspectRatio(1f)
                            .clip(RoundedCornerShape(20.dp)),
                    )
                    LifecycleResumeEffect(view) {
                        view.decodeContinuous { result -> scanned(result.text) }
                        view.resume()
                        onPauseOrDispose { view.stopDecoding(); view.pause() }
                    }
                }
                if (message.isNotEmpty()) {
                    Text(
                        message,
                        color = scheme.error,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        },
        confirmButton = {
            Column(
                Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                ActionButton(
                    label = "Open QR image",
                    icon = Icons.Outlined.Image,
                    onClick = chooseImage,
                    modifier = Modifier.fillMaxWidth(),
                    colors = ButtonDefaults.filledTonalButtonColors(),
                    topCorner = 22.dp,
                    bottomCorner = 4.dp,
                    pressedTopCorner = 16.dp,
                    pressedBottomCorner = 6.dp,
                )
                ActionButton(
                    label = "Cancel",
                    icon = Icons.Outlined.Close,
                    onClick = dismiss,
                    modifier = Modifier.fillMaxWidth(),
                    colors = ButtonDefaults.filledTonalButtonColors(),
                    topCorner = 4.dp,
                    bottomCorner = 22.dp,
                    pressedTopCorner = 6.dp,
                    pressedBottomCorner = 16.dp,
                )
            }
        },
    )
}

internal suspend fun readQrImage(resolver: ContentResolver, uri: Uri) = withContext(Dispatchers.IO) {
    val bitmap = ImageDecoder.decodeBitmap(ImageDecoder.createSource(resolver, uri)) { decoder, info, _ ->
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        decoder.setTargetSampleSize((maxOf(info.size.width, info.size.height) / 1600).coerceAtLeast(1))
    }
    val pixels = IntArray(bitmap.width * bitmap.height)
    bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
    val source = RGBLuminanceSource(bitmap.width, bitmap.height, pixels)
    QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source))).text
}
