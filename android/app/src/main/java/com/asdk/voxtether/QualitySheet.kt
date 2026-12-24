package com.asdk.voxtether

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.text.DecimalFormat

private data class AudioSpec(val rate: Int, val bits: Int, val channels: Int, val float: Boolean = false) {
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
    profile: String, mono: Boolean, format: JSONObject?,
    dismiss: () -> Unit, choose: (String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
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
    ModalBottomSheet(onDismissRequest = { if (!closing) dismiss() }, containerColor = colors.background,
        sheetState = sheetState) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp)
            .padding(bottom = 18.dp)) {
            Text("Audio quality", Modifier.fillMaxWidth().padding(bottom = 18.dp),
                textAlign = TextAlign.Center, style = MaterialTheme.typography.titleLarge)
            if (format != null) {
                val sample = format.getString("sample")
                val live = AudioSpec(format.getInt("rate"), sample.drop(1).toInt(),
                    format.getInt("channels"), sample == "f32")
                RowGroup {
                    Row(Modifier.fillMaxWidth().background(colors.surface).padding(horizontal = 14.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Icon(Icons.Outlined.GraphicEq, null, Modifier.size(21.dp), tint = colors.primary)
                        Column(Modifier.weight(1f)) {
                            Text("Streaming · ${format.optString("profile")}", color = colors.primary)
                            Text(live.description, color = colors.onSurfaceVariant,
                                style = MaterialTheme.typography.labelLarge)
                        }
                    }
                }
                Text("Next connection", Modifier.padding(start = 12.dp, top = 14.dp, bottom = 8.dp),
                    color = colors.onSurfaceVariant, style = MaterialTheme.typography.labelLarge)
            }
            @Composable
            fun option(label: String, icon: ImageVector, spec: AudioSpec) {
                val selected = profile == label
                Row(Modifier.fillMaxWidth().background(
                    if (selected) colors.primaryContainer else colors.surface)
                    .selectable(selected, role = Role.RadioButton) { closeWith { choose(label) } }
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Icon(icon, null, Modifier.size(21.dp), tint = if (selected) colors.primary else colors.onSurfaceVariant)
                    Column(Modifier.weight(1f)) {
                        Text(label, style = MaterialTheme.typography.titleMedium)
                        Text("Up to ${spec.description}", color = colors.onSurfaceVariant,
                            style = MaterialTheme.typography.labelLarge)
                    }
                    if (selected) Icon(Icons.Outlined.Check, null, tint = colors.primary)
                }
            }
            RowGroup {
                option("Maximum", Icons.Outlined.GraphicEq, AudioSpec(192000, 32, if (mono) 1 else 8))
                option("Balanced", Icons.Outlined.Tune, AudioSpec(48000, 16, if (mono) 1 else 2))
                option("Data saver", Icons.Outlined.DataSaverOn, AudioSpec(24000, 16, 1))
            }
        }
    }
}
