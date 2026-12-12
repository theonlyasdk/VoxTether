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
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import kotlin.math.log10
import kotlin.math.roundToInt

@Composable
internal fun LiveWaveform(style: String) {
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
            val ribbon = style == "Ribbon"
            val heights = FloatArray(samples.size) { index ->
                val level = ((60f + 20f * log10(samples[index].coerceAtLeast(0.001f))) / 60f).coerceIn(0f, 1f)
                val t = (minOf(index, samples.lastIndex - index) / 9f).coerceAtMost(1f)
                level * mid * .88f * t * t * (3f - 2f * t)
            }
            if (ribbon) {
                val path = Path()
                for (sign in listOf(-1, 1)) {
                    path.moveTo(step / 2, mid)
                    for (i in 1..heights.lastIndex) {
                        val x = step * i
                        val y = mid + sign * heights[i]
                        path.cubicTo(x, mid + sign * heights[i - 1], x, y, x + step / 2, y)
                    }
                }
                drawPath(path, tint, alpha = .16f)
                drawPath(path, tint, style = Stroke(1.6.dp.toPx()))
            } else heights.forEachIndexed { index, height ->
                val x = step * (index + .5f)
                val opacity = .48f + .52f * index / samples.lastIndex
                if (style == "Dots") {
                    val count = (height / step).roundToInt()
                    for (j in -count..count) {
                        drawCircle(tint, step * .32f, Offset(x, mid + j * step), alpha = opacity)
                    }
                } else {
                    val top = Offset(x, mid - height)
                    val bottom = Offset(x, mid + height)
                    drawLine(tint, top, bottom, step * 1.65f, StrokeCap.Round, alpha = height / mid * .13f)
                    drawLine(tint, top, bottom, step * .58f, StrokeCap.Round, alpha = opacity)
                }
            }
        }
    }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        Text("Mic peak", color = colors.onSurfaceVariant)
        Text("$peak dBFS", color = if (peak == "0") colors.error else colors.primary)
    }
}
