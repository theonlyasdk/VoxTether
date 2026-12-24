package com.asdk.voxtether

import androidx.compose.animation.core.withInfiniteAnimationFrameNanos
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import kotlin.math.cos
import kotlin.math.log10
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin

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
        WaveformCanvas(history.value, style, Modifier.fillMaxWidth().height(112.dp))
    }
    val peakStyle = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum")
    Row(
        Modifier.fillMaxWidth().height(24.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Mic peak", color = colors.onSurfaceVariant, style = peakStyle, maxLines = 1, softWrap = false)
        Text(
            "$peak dBFS",
            color = if (peak == "0") colors.error else colors.primary,
            style = peakStyle,
            maxLines = 1,
            softWrap = false,
        )
    }
}

@Composable
internal fun WaveformCanvas(
    samples: FloatArray,
    style: String,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val tint = remember(colors) {
        Brush.horizontalGradient(listOf(colors.tertiary, colors.primary, colors.tertiary))
    }
    Canvas(modifier) {
        if (samples.isEmpty()) return@Canvas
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

@Composable
internal fun rememberSampleWaveform(): FloatArray {
    var phase by remember { mutableFloatStateOf(0f) }
    var reduceMotion by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        val scale = coroutineContext[MotionDurationScale]
        snapshotFlow { scale?.scaleFactor == 0f }.collect { reduceMotion = it }
    }
    LaunchedEffect(reduceMotion) {
        if (reduceMotion) return@LaunchedEffect
        var lastNanos = 0L
        while (true) {
            withInfiniteAnimationFrameNanos { nanos ->
                if (lastNanos != 0L) {
                    val dt = (nanos - lastNanos) / 1_000_000_000f
                    phase += dt * 3.2f
                }
                lastNanos = nanos
            }
        }
    }
    return remember(phase) {
        FloatArray(48) { index ->
            val x = index / 47f * 6.283185f
            val wave = 0.45f +
                0.28f * sin(x * 2.1f - phase) +
                0.18f * sin(x * 4.7f + phase * 1.4f) +
                0.10f * cos(x * 7.3f - phase * 0.8f)
            val env = wave.coerceIn(0.08f, 0.95f)
            10f.pow((env - 1f) * 2.1f)
        }
    }
}
