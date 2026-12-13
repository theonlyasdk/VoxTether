package com.asdk.voxtether

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun ConnectionGuide(mode: String, networkSettings: () -> Unit, back: () -> Unit) {
    var usb by rememberSaveable { mutableStateOf(mode == "USB") }
    val colors = MaterialTheme.colorScheme
    Column(Modifier.fillMaxWidth().pageScroll().padding(bottom = 18.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Image(painterResource(R.drawable.connection_guide), null,
            Modifier.widthIn(max = 510.dp).fillMaxWidth().aspectRatio(2.4f).clip(MaterialTheme.shapes.medium))
        Text("From phone to desktop", Modifier.padding(vertical = 12.dp),
            style = MaterialTheme.typography.headlineLarge.copy(fontSize = 33.sp, lineHeight = 39.sp),
            textAlign = TextAlign.Center)
        Surface(shape = CircleShape, color = colors.surface) {
            Row(Modifier.padding(5.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                listOf("Wi-Fi", "USB").forEach { name ->
                    val wired = name == "USB"
                    val selected = usb == wired
                    Button({ usb = wired }, Modifier.weight(1f).heightIn(min = 46.dp),
                        colors = if (selected) ButtonDefaults.buttonColors()
                            else ButtonDefaults.buttonColors(colors.surface, colors.onSurface)) {
                        Icon(if (wired) Icons.Outlined.Usb else Icons.Outlined.Wifi, null, Modifier.size(19.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(name)
                    }
                }
            }
        }
        Spacer(Modifier.height(10.dp))
        if (usb) {
            GuideStep(Icons.Outlined.Cable, "Plug in your phone",
                "Use a data cable. If this computer is authorized for USB debugging and has ADB, VoxTether connects automatically. Otherwise enable USB tethering.")
            FilledTonalButton(networkSettings, Modifier.fillMaxWidth().padding(start = 54.dp)) {
                Icon(Icons.Outlined.Settings, null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("Open USB settings")
            }
        } else {
            GuideStep(Icons.Outlined.Wifi, "Join the same network",
                "Connect your phone and computer to the same Wi-Fi. Guest networks may block other devices.")
        }
        val transport = if (usb) "USB" else "Wi-Fi"
        GuideStep(Icons.Outlined.MicNone, "Start hosting",
            "Choose $transport in VoxTether on both devices. Tap Start hosting on your phone and allow microphone access.")
        GuideStep(Icons.Outlined.Laptop, "Pair your computer",
            if (usb) "Approve the first connection on your phone. For tethering, select your phone on the desktop and enter its code."
            else "Tap Scan PC QR code and point your camera at the computer’s Wi-Fi code. For manual pairing, approve the connection on your phone.")
        GuideStep(Icons.Outlined.GraphicEq, "Check your sound",
            "Speak and watch the waveform. In your call app, choose the input listed under Virtual microphone on the desktop.")
        Button(back, Modifier.fillMaxWidth().padding(top = 12.dp).heightIn(min = 50.dp)) {
            Icon(Icons.Outlined.Check, null)
            Spacer(Modifier.width(8.dp))
            Text("Back to VoxTether")
        }
    }
}

@Composable
private fun GuideStep(icon: ImageVector, title: String, detail: String) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().padding(vertical = 11.dp), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Surface(Modifier.size(40.dp), shape = CircleShape, color = colors.primaryContainer) {
            Icon(icon, null, Modifier.padding(9.dp), tint = colors.primary)
        }
        Column {
            Text(title, style = MaterialTheme.typography.titleMedium)
            Spacer(Modifier.height(3.dp))
            Text(detail, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        }
    }
}
