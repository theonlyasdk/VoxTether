package com.asdk.voxtether

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject
import java.text.DecimalFormat

private data class AudioSpec(val rate: Int, val bits: Int, val channels: Int, val float: Boolean = false) {
    val bitrate: String get() {
        val kbps = rate * bits * channels / 1000.0
        return if (kbps >= 1000) DecimalFormat("0.###").format(kbps / 1000) + " Mbps"
            else DecimalFormat("0.###").format(kbps) + " kbps"
    }
    val description: String get() {
        val layout = when (channels) {
            1 -> "Mono"
            2 -> "Stereo"
            else -> "$channels ch"
        }
        val depth = if (float) "32-bit float" else "$bits-bit"
        return DecimalFormat("0.###").format(rate / 1000.0) + " kHz · $depth · $layout"
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun QualitySheet(
    profile: String, mono: Boolean, format: JSONObject?, inputId: Int,
    dismiss: () -> Unit, choose: (String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    ModalBottomSheet(onDismissRequest = dismiss, containerColor = colors.background,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp)
            .padding(bottom = 22.dp), verticalArrangement = Arrangement.spacedBy(9.dp)) {
            Text("Audio quality", Modifier.fillMaxWidth().padding(bottom = 6.dp),
                textAlign = TextAlign.Center, style = MaterialTheme.typography.titleLarge.copy(fontSize = 28.sp))
            if (format != null) {
                val sample = format.getString("sample")
                val live = AudioSpec(format.getInt("rate"), sample.drop(1).toInt(),
                    format.getInt("channels"), sample == "f32")
                Text("Streaming · ${format.optString("profile")}", color = colors.primary)
                Text("${live.description} · ${live.bitrate}", style = MaterialTheme.typography.bodyMedium)
                Text("Next connection", Modifier.padding(top = 8.dp), color = colors.onSurfaceVariant)
            }
            @Composable
            fun option(label: String, icon: ImageVector, spec: AudioSpec) {
                val selected = profile == label
                Row(Modifier.fillMaxWidth().background(
                    if (selected) colors.primaryContainer else colors.surface)
                    .selectable(selected, role = Role.RadioButton) { choose(label) }.padding(16.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Icon(icon, null, Modifier.size(23.dp), tint = if (selected) colors.primary else colors.onSurfaceVariant)
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(label, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                            if (selected) Icon(Icons.Outlined.Check, null, tint = colors.primary)
                        }
                        Text("Up to ${spec.description}", style = MaterialTheme.typography.labelLarge)
                        Text("${spec.bitrate} peak PCM bitrate", color = colors.onSurfaceVariant,
                            style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
            RowGroup {
                option("Maximum", Icons.Outlined.GraphicEq, AudioSpec(192000, 32, if (mono) 1 else 8))
                option("Balanced", Icons.Outlined.Tune, AudioSpec(48000, 16, if (mono) 1 else 2))
                option("Data saver", Icons.Outlined.DataSaverOn, AudioSpec(24000, 16, 1))
            }
            InputCapabilities(inputId)
        }
    }
}

@Composable
private fun InputCapabilities(inputId: Int) {
    val manager = LocalContext.current.getSystemService(AudioManager::class.java)
    var device by remember(manager, inputId) { mutableStateOf(manager.inputDevice(inputId)) }
    DisposableEffect(manager, inputId) {
        val callback = object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) {
                device = manager.inputDevice(inputId)
            }
            override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) {
                device = manager.inputDevice(inputId)
            }
        }
        manager.registerAudioDeviceCallback(callback, null)
        onDispose { manager.unregisterAudioDeviceCallback(callback) }
    }

    val input = device
    val colors = MaterialTheme.colorScheme
    Text("Input capabilities", Modifier.padding(start = 12.dp, top = 10.dp),
        style = MaterialTheme.typography.labelLarge, color = colors.onSurfaceVariant)
    RowGroup {
        if (input == null) {
            Capability(Icons.Outlined.MicOff, "Microphone", "Unavailable")
        } else {
            val rates = input.sampleRates.distinct().sorted().joinToString(", ") {
                DecimalFormat("0.###").format(it / 1000.0)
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
            Capability(Icons.Outlined.MicNone, name, input.productName.toString())
            Capability(Icons.Outlined.GraphicEq, "Sample rates", if (rates.isEmpty()) "" else "$rates kHz")
            Capability(Icons.Outlined.Tune, "PCM depth", encodings)
            Capability(Icons.Outlined.SurroundSound, "Channels", channels)
        }
    }
}

@Composable
private fun Capability(icon: ImageVector, label: String, value: String) {
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surface).padding(14.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge)
        Text(value.ifBlank { "Unspecified" }, Modifier.weight(1.25f), textAlign = TextAlign.End,
            style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
