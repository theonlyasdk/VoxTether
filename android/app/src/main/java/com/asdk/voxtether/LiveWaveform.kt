package com.asdk.voxtether

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlin.math.log10
import kotlin.math.roundToInt

@Composable
internal fun LiveWaveform() {
    val history = HostService.waveform.collectAsStateWithLifecycle()
    val colors = MaterialTheme.colorScheme
    val tint = remember(colors) {
        Brush.horizontalGradient(listOf(colors.tertiary, colors.primary, colors.tertiary))
    }
    var reduceMotion by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        val scale = coroutineContext[MotionDurationScale]
        snapshotFlow { scale?.scaleFactor == 0f }.collect { reduceMotion = it }
    }
    val peak by remember(history) {
        derivedStateOf {
            val samples = history.value
            var maximum = 0f
            for (index in samples.size - 6 until samples.size) maximum = maxOf(maximum, samples[index])
            if (maximum > 0f) (20 * log10(maximum)).roundToInt().toString() else "−∞"
        }
    }
    if (!reduceMotion) {
        Canvas(Modifier.fillMaxWidth().height(112.dp)) {
            val samples = history.value
            val step = size.width / samples.size
            val mid = center.y
            samples.forEachIndexed { index, amplitude ->
                val x = step * (index + 0.5f)
                val level = ((60f + 20f * log10(amplitude.coerceAtLeast(0.001f))) / 60f).coerceIn(0f, 1f)
                val height = level * mid * 0.88f
                val opacity = 0.28f + 0.72f * index / samples.lastIndex
                val top = Offset(x, mid - height)
                val bottom = Offset(x, mid + height)
                drawLine(tint, top, bottom, step * 1.65f, StrokeCap.Round, alpha = level * 0.13f)
                drawLine(tint, top, bottom, step * 0.58f, StrokeCap.Round, alpha = opacity)
            }
        }
    }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        Text("Mic peak", color = colors.onSurfaceVariant)
        Text("$peak dBFS", color = if (peak == "0") colors.error else colors.primary)
    }
}
