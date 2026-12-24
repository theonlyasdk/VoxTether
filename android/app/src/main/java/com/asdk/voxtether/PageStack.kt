package com.asdk.voxtether

import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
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
    var exiting by mutableStateOf(false)
}

@Composable
internal fun PageStack(
    modifier: Modifier,
    content: @Composable (String, (String) -> Unit, () -> Unit) -> Unit,
) {
    val pages = remember { mutableStateListOf(Page("")) }
    val current = pages.last()
    val scope = rememberCoroutineScope()
    val settleSpec = remember {
        spring<Float>(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = 420f)
    }

    fun finishBack(target: Page) {
        if (target.exiting || pages.size <= 1 || pages.last() !== target) return
        target.exiting = true
        scope.launch {
            try {
                target.offset.animateTo(1f, settleSpec)
                pages.remove(target)
            } catch (cancelled: CancellationException) {
                target.exiting = false
                throw cancelled
            }
        }
    }

    PredictiveBackHandler(enabled = pages.size > 1 && !current.exiting) { events ->
        val target = pages.last()
        if (target.name.isEmpty() || target.exiting) {
            events.collect {}
            return@PredictiveBackHandler
        }
        try {
            events.collect { target.offset.snapTo(it.progress.coerceIn(0f, 1f)) }
            finishBack(target)
        } catch (cancelled: CancellationException) {
            if (!target.exiting && pages.contains(target)) {
                scope.launch {
                    target.offset.animateTo(0f, settleSpec)
                }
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
                    if (page.name.isNotEmpty() && !page.exiting) {
                        page.offset.animateTo(0f, settleSpec)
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
                        if (visible && !page.exiting) pages.add(Page(name))
                    }, {
                        if (visible && !page.exiting && pages.size > 1) finishBack(page)
                    })
                }
            }
        }
    }
}
