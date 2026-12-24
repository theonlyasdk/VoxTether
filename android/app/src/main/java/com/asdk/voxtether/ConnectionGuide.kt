package com.asdk.voxtether

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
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
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt

@Composable
internal fun ConnectionGuide(mode: String, networkSettings: () -> Unit, back: () -> Unit) {
    var usb by rememberSaveable { mutableStateOf(mode == "USB") }
    val colors = MaterialTheme.colorScheme
    val sliderProgress by animateFloatAsState(
        targetValue = if (usb) 1f else 0f,
        animationSpec = spring(dampingRatio = 0.88f, stiffness = Spring.StiffnessMediumLow),
        label = "guideTransportSlider",
    )
    Column(Modifier.fillMaxWidth().pageScroll().padding(bottom = 18.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Image(painterResource(R.drawable.connection_guide), null,
            Modifier.widthIn(max = 510.dp).fillMaxWidth().aspectRatio(2.4f).clip(MaterialTheme.shapes.medium))
        Text("From phone to desktop", Modifier.padding(vertical = 12.dp),
            style = MaterialTheme.typography.headlineLarge.copy(fontSize = 33.sp, lineHeight = 39.sp),
            textAlign = TextAlign.Center)
        Surface(shape = CircleShape, color = colors.surface) {
            Layout(
                modifier = Modifier.padding(5.dp).height(46.dp),
                content = {
                    Box(Modifier.clip(CircleShape).background(colors.primary))
                    listOf("Wi-Fi" to false, "USB" to true).forEach { (name, wired) ->
                        val isSelected = usb == wired
                        val interaction = remember { MutableInteractionSource() }
                        val pressed by interaction.collectIsPressedAsState()
                        val pressScale by animateFloatAsState(
                            targetValue = if (pressed) 0.95f else 1f,
                            animationSpec = spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium),
                            label = "guideTabScale_$name",
                        )
                        val contentTint by animateColorAsState(
                            targetValue = if (isSelected) colors.onPrimary else colors.onSurface,
                            animationSpec = tween(200),
                            label = "guideTabTint_$name",
                        )
                        Row(
                            Modifier
                                .fillMaxHeight()
                                .clip(CircleShape)
                                .graphicsLayer {
                                    scaleX = pressScale
                                    scaleY = pressScale
                                }
                                .semantics { selected = isSelected }
                                .clickable(
                                    interactionSource = interaction,
                                    indication = null,
                                    role = Role.Tab,
                                    onClick = { usb = wired },
                                ),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.Center,
                        ) {
                            Icon(
                                if (wired) Icons.Outlined.Usb else Icons.Outlined.Wifi,
                                null,
                                Modifier.size(19.dp),
                                tint = contentTint,
                            )
                            Spacer(Modifier.width(8.dp))
                            Text(
                                name,
                                color = contentTint,
                                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Medium),
                                maxLines = 1,
                                softWrap = false,
                            )
                        }
                    }
                },
            ) { measurables, constraints ->
                val gapPx = 4.dp.roundToPx()
                val totalWidth = constraints.maxWidth
                val tabWidth = ((totalWidth - gapPx) / 2).coerceAtLeast(0)
                val height = constraints.maxHeight
                val fixed = Constraints.fixed(tabWidth, height)
                val indicator = measurables[0].measure(fixed)
                val wifiTab = measurables[1].measure(fixed)
                val usbTab = measurables[2].measure(fixed)
                val indicatorX = ((tabWidth + gapPx) * sliderProgress).roundToInt()
                layout(totalWidth, height) {
                    indicator.placeRelative(indicatorX, 0)
                    wifiTab.placeRelative(0, 0)
                    usbTab.placeRelative(tabWidth + gapPx, 0)
                }
            }
        }
        Spacer(Modifier.height(10.dp))
        AnimatedContent(
            targetState = usb,
            transitionSpec = {
                val direction = if (targetState) 1 else -1
                (fadeIn(tween(220)) + slideInHorizontally(
                    animationSpec = spring(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow),
                    initialOffsetX = { (it * 0.12f * direction).roundToInt() },
                )).togetherWith(
                    fadeOut(tween(140)) + slideOutHorizontally(
                        animationSpec = tween(160),
                        targetOffsetX = { (-it * 0.08f * direction).roundToInt() },
                    ),
                ).using(SizeTransform(clip = false))
            },
            label = "guideContent",
        ) { wired ->
            Column(Modifier.fillMaxWidth()) {
                if (wired) {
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
                val transport = if (wired) "USB" else "Wi-Fi"
                GuideStep(Icons.Outlined.MicNone, "Start hosting",
                    "Choose $transport in VoxTether on both devices. Tap Start hosting on your phone and allow microphone access.")
                GuideStep(Icons.Outlined.Laptop, "Pair your computer",
                    if (wired) "Approve the first connection on your phone. For tethering, select your phone on the desktop and enter its code."
                    else "Tap Scan PC QR code and point your camera at the computer’s Wi-Fi code. For manual pairing, approve the connection on your phone.")
                GuideStep(Icons.Outlined.GraphicEq, "Check your sound",
                    "Speak and watch the waveform. In your call app, choose the input listed under Virtual microphone on the desktop.")
            }
        }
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
