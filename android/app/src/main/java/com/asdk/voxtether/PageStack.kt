package com.asdk.voxtether

import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.clearAndSetSemantics
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

private class Page(val name: String) {
    val offset = Animatable(if (name.isEmpty()) 0f else 1f)
}

@Composable
internal fun PageStack(
    modifier: Modifier,
    content: @Composable (String, (String) -> Unit, () -> Unit) -> Unit,
) {
    val pages = remember { mutableStateListOf(Page("")) }
    val current = pages.last()
    val scope = rememberCoroutineScope()
    var moving by remember { mutableStateOf(false) }
    val easing = remember { CubicBezierEasing(0.22f, 0.8f, 0.25f, 1f) }

    fun finishBack() {
        moving = true
        scope.launch {
            val duration = (260 * (1f - current.offset.value)).toInt().coerceAtLeast(1)
            current.offset.animateTo(1f, tween(duration, easing = easing))
            pages.remove(current)
            moving = false
        }
    }

    PredictiveBackHandler(enabled = pages.size > 1) { events ->
        if (moving || pages.last() !== current) {
            events.collect {}
            return@PredictiveBackHandler
        }
        moving = true
        try {
            events.collect { current.offset.snapTo(it.progress.coerceIn(0f, 1f)) }
            finishBack()
        } catch (cancelled: CancellationException) {
            scope.launch {
                current.offset.animateTo(0f, tween(180, easing = easing))
                moving = false
            }
            throw cancelled
        }
    }

    Box(modifier.clipToBounds()) {
        pages.forEachIndexed { index, page ->
            key(page) {
                val above = pages.getOrNull(index + 1)
                val visible = above == null
                LaunchedEffect(page) {
                    if (page.name.isNotEmpty()) {
                        moving = true
                        page.offset.animateTo(0f, tween(320, easing = easing))
                        moving = false
                    }
                }
                Box(Modifier.fillMaxSize().graphicsLayer {
                    val cover = above?.let { 1f - it.offset.value } ?: 0f
                    translationX = size.width * (page.offset.value - cover * 0.25f)
                    alpha = 1f - cover * 0.35f
                }.background(MaterialTheme.colorScheme.background)
                    .pointerInput(Unit) {
                        // Include even empty areas in hit testing so taps never reach the page below.
                        awaitPointerEventScope { while (true) awaitPointerEvent() }
                    }
                    .then(if (visible) Modifier else Modifier.clearAndSetSemantics {})) {
                    content(page.name, { name ->
                        if (visible && !moving) pages.add(Page(name))
                    }, {
                        if (visible && !moving && pages.size > 1) finishBack()
                    })
                }
            }
        }
    }
}
