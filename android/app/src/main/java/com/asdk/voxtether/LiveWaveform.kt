package com.asdk.voxtether

import androidx.compose.animation.core.withInfiniteAnimationFrameNanos
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.dp
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.log10
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin

private const val WAVEFORM_COUNT = 48

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun LiveWaveform(
    style: String,
    onLongPress: () -> Unit = {},
) {
    val colors = MaterialTheme.colorScheme
    val haptics = LocalHapticFeedback.current
    var reduceMotion by remember { mutableStateOf(false) }
    var peakText by remember { mutableStateOf("−∞") }
    var frameTick by remember { mutableLongStateOf(0L) }

    val previousSamples = remember { FloatArray(WAVEFORM_COUNT) }
    val targetSamples = remember { FloatArray(WAVEFORM_COUNT) }
    val displaySamples = remember { FloatArray(WAVEFORM_COUNT) }
    val heightsBuffer = remember { FloatArray(WAVEFORM_COUNT) }
    val peakHoldBuffer = remember { FloatArray(WAVEFORM_COUNT) }
    val paths = remember { Array(3) { Path() } }
    var sampleTransition by remember { mutableFloatStateOf(0f) }

    LaunchedEffect(Unit) {
        val scale = coroutineContext[MotionDurationScale]
        snapshotFlow { scale?.scaleFactor == 0f }.collect { reduceMotion = it }
    }

    // Collect audio peaks without triggering composable recomposition on every packet.
    LaunchedEffect(Unit) {
        HostService.waveform.collect { incoming ->
            val len = min(incoming.size, WAVEFORM_COUNT)
            for (i in 0 until len) {
                previousSamples[i] = targetSamples[i]
                targetSamples[i] = incoming[i]
            }
            sampleTransition = 1f

            var maximum = 0f
            for (index in (len - 6).coerceAtLeast(0) until len) {
                maximum = maxOf(maximum, incoming[index])
            }
            val nextPeak = if (maximum > 0f) (20 * log10(maximum)).roundToInt().toString() else "−∞"
            if (nextPeak != peakText) {
                peakText = nextPeak
            }
        }
    }

    LaunchedEffect(reduceMotion) {
        if (reduceMotion) return@LaunchedEffect
        var lastNanos = 0L
        while (true) {
            withInfiniteAnimationFrameNanos { nanos ->
                val dt = if (lastNanos == 0L) 0.016f
                else ((nanos - lastNanos) / 1_000_000_000f).coerceIn(0.001f, 0.05f)
                lastNanos = nanos

                if (sampleTransition > 0f) {
                    sampleTransition = (sampleTransition - dt / 0.030f).coerceAtLeast(0f)
                }
                val blend = 1f - sampleTransition
                val attackRate = 1f - exp(-dt * 28f)
                val decayRate = 1f - exp(-dt * 12f)
                val holdDecay = dt * 0.22f

                for (i in 0 until WAVEFORM_COUNT) {
                    val interpolated = previousSamples[i] + (targetSamples[i] - previousSamples[i]) * blend
                    val current = displaySamples[i]
                    val rate = if (interpolated >= current) attackRate else decayRate
                    val smoothed = current + (interpolated - current) * rate
                    displaySamples[i] = smoothed

                    val level = dbNormalized(smoothed)
                    peakHoldBuffer[i] = maxOf(level, (peakHoldBuffer[i] - holdDecay).coerceAtLeast(0f))
                }
                frameTick = nanos
            }
        }
    }

    if (!reduceMotion) {
        val brush = remember(colors.tertiary, colors.primary) {
            Brush.horizontalGradient(listOf(colors.tertiary, colors.primary, colors.tertiary))
        }
        val pressInteraction = remember { MutableInteractionSource() }
        Canvas(
            Modifier
                .fillMaxWidth()
                .height(112.dp)
                .clip(MaterialTheme.shapes.small)
                .combinedClickable(
                    interactionSource = pressInteraction,
                    indication = null,
                    onClick = {},
                    onLongClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        onLongPress()
                    },
                ),
        ) {
            @Suppress("UNUSED_VARIABLE")
            val tick = frameTick
            drawWaveform(
                samples = displaySamples,
                peakHold = peakHoldBuffer,
                heights = heightsBuffer,
                paths = paths,
                style = style,
                primary = colors.primary,
                tertiary = colors.tertiary,
                gradient = brush,
            )
        }
    }
    val peakStyle = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum")
    Row(
        Modifier.fillMaxWidth().height(24.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Mic peak", color = colors.onSurfaceVariant, style = peakStyle, maxLines = 1, softWrap = false)
        Text(
            "$peakText dBFS",
            color = if (peakText == "0") colors.error else colors.primary,
            style = peakStyle,
            maxLines = 1,
            softWrap = false,
        )
    }
}

@Composable
internal fun SampleWaveformCanvas(
    style: String,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    var reduceMotion by remember { mutableStateOf(false) }
    var frameNanos by remember { mutableLongStateOf(0L) }
    val sampleBuffer = remember { FloatArray(WAVEFORM_COUNT) }
    val heightsBuffer = remember { FloatArray(WAVEFORM_COUNT) }
    val peakHoldBuffer = remember { FloatArray(WAVEFORM_COUNT) }
    val paths = remember { Array(3) { Path() } }

    LaunchedEffect(Unit) {
        val scale = coroutineContext[MotionDurationScale]
        snapshotFlow { scale?.scaleFactor == 0f }.collect { reduceMotion = it }
    }
    LaunchedEffect(reduceMotion) {
        if (reduceMotion) return@LaunchedEffect
        var lastNanos = 0L
        var elapsed = 0f
        while (true) {
            withInfiniteAnimationFrameNanos { nanos ->
                if (lastNanos != 0L) {
                    elapsed += ((nanos - lastNanos) / 1_000_000_000f).coerceIn(0f, 0.05f) * 3.2f
                }
                lastNanos = nanos
                for (index in 0 until WAVEFORM_COUNT) {
                    val x = index / 47f * 6.283185f
                    val wave = 0.45f +
                        0.28f * sin(x * 2.1f - elapsed) +
                        0.18f * sin(x * 4.7f + elapsed * 1.4f) +
                        0.10f * cos(x * 7.3f - elapsed * 0.8f)
                    val env = wave.coerceIn(0.08f, 0.95f)
                    val value = 10f.pow((env - 1f) * 2.1f)
                    sampleBuffer[index] = value
                    val level = dbNormalized(value)
                    peakHoldBuffer[index] = maxOf(level, (peakHoldBuffer[index] - 0.008f).coerceAtLeast(0f))
                }
                frameNanos = nanos
            }
        }
    }
    val brush = remember(colors.tertiary, colors.primary) {
        Brush.horizontalGradient(listOf(colors.tertiary, colors.primary, colors.tertiary))
    }
    Canvas(modifier) {
        @Suppress("UNUSED_VARIABLE")
        val tick = frameNanos
        if (reduceMotion) {
            for (index in 0 until WAVEFORM_COUNT) {
                val x = index / 47f * 6.283185f
                val env = (0.45f + 0.25f * sin(x * 2.1f)).coerceIn(0.1f, 0.9f)
                sampleBuffer[index] = 10f.pow((env - 1f) * 2.1f)
                peakHoldBuffer[index] = dbNormalized(sampleBuffer[index])
            }
        }
        drawWaveform(
            samples = sampleBuffer,
            peakHold = peakHoldBuffer,
            heights = heightsBuffer,
            paths = paths,
            style = style,
            primary = colors.primary,
            tertiary = colors.tertiary,
            gradient = brush,
        )
    }
}

private fun dbNormalized(sample: Float): Float =
    ((60f + 20f * log10(sample.coerceAtLeast(0.001f))) / 60f).coerceIn(0f, 1f)

private fun columnTint(primary: Color, tertiary: Color, fraction: Float): Color {
    val weight = 1f - abs(fraction * 2f - 1f)
    return lerp(tertiary, primary, weight)
}

private fun DrawScope.drawWaveform(
    samples: FloatArray,
    peakHold: FloatArray,
    heights: FloatArray,
    paths: Array<Path>,
    style: String,
    primary: Color,
    tertiary: Color,
    gradient: Brush,
) {
    val count = min(samples.size, heights.size)
    if (count == 0) return
    val step = size.width / count
    val mid = center.y
    val lastIdx = count - 1
    for (i in 0 until count) {
        val level = dbNormalized(samples[i])
        val edge = (minOf(i, lastIdx - i) / 9f).coerceAtMost(1f)
        heights[i] = level * mid * 0.88f * edge * edge * (3f - 2f * edge)
    }

    when (style) {
        "Ribbon" -> {
            val path = paths[0]
            path.reset()
            for (sign in -1..1 step 2) {
                path.moveTo(step / 2f, mid)
                for (i in 1 until count) {
                    val x = step * i
                    val y = mid + sign * heights[i]
                    path.cubicTo(x, mid + sign * heights[i - 1], x, y, x + step / 2f, y)
                }
            }
            drawPath(path, gradient, alpha = 0.16f)
            drawPath(path, gradient, style = Stroke(1.6.dp.toPx()))
        }

        "Dots" -> {
            val radius = step * 0.32f
            for (i in 0 until count) {
                val x = step * (i + 0.5f)
                val opacity = 0.48f + 0.52f * i / lastIdx
                val tint = columnTint(primary, tertiary, i / lastIdx.toFloat())
                val dots = (heights[i] / step).roundToInt()
                for (j in -dots..dots) {
                    drawCircle(tint, radius, Offset(x, mid + j * step), alpha = opacity)
                }
            }
        }

        "Equalizer" -> {
            val segHeight = (step * 0.62f).coerceAtLeast(3.dp.toPx())
            val segGap = (step * 0.28f).coerceAtLeast(1.5.dp.toPx())
            val pitch = segHeight + segGap
            val barWidth = step * 0.66f
            val corner = CornerRadius(barWidth * 0.35f, barWidth * 0.35f)
            val capHeight = 2.dp.toPx().coerceAtMost(segHeight * 0.6f)
            for (i in 0 until count) {
                val x = step * (i + 0.5f) - barWidth / 2f
                val opacity = 0.46f + 0.54f * i / lastIdx
                val tint = columnTint(primary, tertiary, i / lastIdx.toFloat())
                val segs = (heights[i] / pitch).toInt()
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(x, mid - segHeight / 2f),
                    size = Size(barWidth, segHeight),
                    cornerRadius = corner,
                    alpha = opacity * 0.65f,
                )
                for (s in 1..segs) {
                    val offset = s * pitch
                    drawRoundRect(
                        color = tint,
                        topLeft = Offset(x, mid - offset - segHeight / 2f),
                        size = Size(barWidth, segHeight),
                        cornerRadius = corner,
                        alpha = opacity,
                    )
                    drawRoundRect(
                        color = tint,
                        topLeft = Offset(x, mid + offset - segHeight / 2f),
                        size = Size(barWidth, segHeight),
                        cornerRadius = corner,
                        alpha = opacity,
                    )
                }
                val edge = (minOf(i, lastIdx - i) / 9f).coerceAtMost(1f)
                val holdOffset = peakHold[i] * mid * 0.88f * edge * edge * (3f - 2f * edge)
                if (holdOffset > pitch * 0.9f) {
                    drawRoundRect(
                        color = primary,
                        topLeft = Offset(x, mid - holdOffset - capHeight / 2f),
                        size = Size(barWidth, capHeight),
                        cornerRadius = corner,
                        alpha = opacity * 0.9f,
                    )
                    drawRoundRect(
                        color = primary,
                        topLeft = Offset(x, mid + holdOffset - capHeight / 2f),
                        size = Size(barWidth, capHeight),
                        cornerRadius = corner,
                        alpha = opacity * 0.9f,
                    )
                }
            }
        }

        "Horizon" -> {
            val base = size.height * 0.90f
            val maxRise = size.height * 0.80f
            val strokePath = paths[0]
            val fillPath = paths[1]
            strokePath.reset()
            fillPath.reset()

            var prevY = base - (heights[0] / (mid * 0.88f).coerceAtLeast(1f)) * maxRise
            strokePath.moveTo(step * 0.5f, prevY)
            fillPath.moveTo(step * 0.5f, base)
            fillPath.lineTo(step * 0.5f, prevY)

            for (i in 1 until count) {
                val prevX = step * (i - 0.5f)
                val curX = step * (i + 0.5f)
                val ctrlX = (prevX + curX) * 0.5f
                val norm = (heights[i] / (mid * 0.88f).coerceAtLeast(1f)).coerceIn(0f, 1f)
                val curY = base - norm * maxRise
                strokePath.cubicTo(ctrlX, prevY, ctrlX, curY, curX, curY)
                fillPath.cubicTo(ctrlX, prevY, ctrlX, curY, curX, curY)
                prevY = curY
            }
            fillPath.lineTo(step * (lastIdx + 0.5f), base)
            fillPath.close()

            drawPath(fillPath, gradient, alpha = 0.22f)
            drawPath(strokePath, gradient, style = Stroke(width = 2.dp.toPx(), cap = StrokeCap.Round))
            drawLine(
                brush = gradient,
                start = Offset(0f, base),
                end = Offset(size.width, base),
                strokeWidth = 1.dp.toPx(),
                alpha = 0.25f,
            )
        }

        "Pulse" -> {
            val maxRadius = min(size.width, size.height) * 0.44f
            var energySum = 0f
            val tailStart = (count - 12).coerceAtLeast(0)
            for (i in tailStart until count) {
                energySum += dbNormalized(samples[i])
            }
            val energy = (energySum / (count - tailStart).coerceAtLeast(1)).coerceIn(0f, 1f)

            val outerRadius = maxRadius * (0.34f + 0.66f * energy)
            val midRadius = maxRadius * (0.22f + 0.48f * energy)
            val coreRadius = (maxRadius * (0.14f + 0.24f * energy)).coerceAtLeast(4.dp.toPx())

            drawCircle(
                color = tertiary,
                radius = outerRadius,
                center = center,
                alpha = 0.14f + 0.16f * energy,
                style = Stroke(width = 2.dp.toPx()),
            )
            drawCircle(
                color = primary,
                radius = midRadius,
                center = center,
                alpha = 0.22f + 0.28f * energy,
            )
            drawCircle(
                color = primary,
                radius = coreRadius,
                center = center,
                alpha = 0.72f + 0.28f * energy,
            )

            val twoPi = (PI * 2.0).toFloat()
            val spokeBase = coreRadius + 3.dp.toPx()
            val spokeRoom = (maxRadius - spokeBase).coerceAtLeast(2.dp.toPx())
            val strokeW = (1.6f * size.width / count * 0.18f).coerceIn(1.5.dp.toPx(), 3.2.dp.toPx())
            for (i in 0 until count) {
                val angle = (i.toFloat() / count) * twoPi - (PI / 2.0).toFloat()
                val level = dbNormalized(samples[i])
                val rEnd = spokeBase + spokeRoom * (0.15f + 0.85f * level)
                val cosA = cos(angle)
                val sinA = sin(angle)
                val tint = lerp(tertiary, primary, level)
                drawLine(
                    color = tint,
                    start = Offset(center.x + cosA * spokeBase, center.y + sinA * spokeBase),
                    end = Offset(center.x + cosA * rEnd, center.y + sinA * rEnd),
                    strokeWidth = strokeW,
                    cap = StrokeCap.Round,
                    alpha = 0.35f + 0.65f * level,
                )
            }
        }

        else -> {
            // "Bars"
            val glowW = step * 1.65f
            val barW = step * 0.58f
            for (i in 0 until count) {
                val h = heights[i]
                val x = step * (i + 0.5f)
                val opacity = 0.48f + 0.52f * i / lastIdx
                val tint = columnTint(primary, tertiary, i / lastIdx.toFloat())
                val top = Offset(x, mid - h)
                val bottom = Offset(x, mid + h)
                drawLine(tint, top, bottom, glowW, StrokeCap.Round, alpha = (h / mid) * 0.13f)
                drawLine(tint, top, bottom, barW, StrokeCap.Round, alpha = opacity)
            }
        }
    }
}
