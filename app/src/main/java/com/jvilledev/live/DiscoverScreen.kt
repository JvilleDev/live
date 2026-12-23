package com.jvilledev.live

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay

/**
 * First run: pick the PC and let it say yes. Nothing to type. The top shows the two devices and the
 * link being made; what there is to do sits at the bottom, under the thumb.
 */
@Composable
fun DiscoverScreen(model: RemoteViewModel, onUsb: () -> Unit) {
    val pairing = model.pairing
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(lifecycle, pairing == null) {
        if (pairing != null) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                model.search()
                delay(2_000)
            }
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        if (maxWidth > maxHeight) {
            // On its side there is no height to stack them.
            Row(Modifier.fillMaxSize(), verticalAlignment = Alignment.Bottom) {
                Status(model, Modifier.weight(1f).fillMaxHeight())
                Actions(model, onUsb, Modifier.weight(1f))
            }
        } else {
            Column(Modifier.fillMaxSize()) {
                Status(model, Modifier.weight(1f))
                Actions(model, onUsb)
            }
        }
    }
}

/** The two devices and, in words, where the link between them stands. */
@Composable
private fun Status(model: RemoteViewModel, modifier: Modifier) {
    val pairing = model.pairing
    val found = model.found
    Column(
        modifier.fillMaxWidth().statusBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Link(active = pairing != null || found.isEmpty(), reached = pairing != null || found.isNotEmpty())
        Text(
            when {
                pairing?.code != null -> "Accept on your PC"
                pairing != null -> "Asking your PC…"
                found.isEmpty() -> "Looking for your PC"
                else -> "Ready to connect"
            },
            color = Bright,
            fontSize = 30.sp,
            lineHeight = 36.sp,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 40.dp),
        )
        Text(
            when {
                pairing != null -> "Only accept if both screens show the same code."
                found.isEmpty() -> "It appears here as soon as Live answers."
                else -> "Tap your PC. You only do this once."
            },
            color = Muted,
            fontSize = 15.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 12.dp),
        )
    }
}

/** What there is to do about it. */
@Composable
private fun Actions(model: RemoteViewModel, onUsb: () -> Unit, modifier: Modifier = Modifier) {
    val pairing = model.pairing
    val found = model.found
    Panel(modifier) {
        if (pairing != null) {
            Approval(pairing, model::cancelPairing)
        } else {
            model.pairingError?.let {
                Text(it, color = Warning, fontSize = 14.sp, modifier = Modifier.padding(bottom = 16.dp))
            }
            if (found.isEmpty()) {
                Step(1, "Same Wi-Fi on phone and PC")
                Step(2, "Live open on the PC")
                Step(3, "Settings > General > Remote control")
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    found.forEach { PcRow(it) { model.pair(it) } }
                }
            }
            TextButton(onClick = onUsb, modifier = Modifier.fillMaxWidth().padding(top = 12.dp).height(48.dp)) {
                Text("Use a USB cable instead", color = Muted, fontSize = 14.sp)
            }
            val browser = LocalUriHandler.current
            TextButton(
                onClick = { browser.openUri("https://www.jville.dev/live/privacidad") },
                modifier = Modifier.fillMaxWidth().height(48.dp),
            ) { Text("Privacy policy", color = Muted, fontSize = 13.sp) }
        }
    }
}

@Composable
private fun Panel(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(
        modifier
            .fillMaxWidth()
            .background(Raised, RoundedCornerShape(topStart = 36.dp, topEnd = 36.dp))
            .navigationBarsPadding()
            .padding(start = 24.dp, end = 24.dp, top = 28.dp, bottom = 12.dp)
            .verticalScroll(rememberScrollState()),
        content = content,
    )
}

/** Phone and PC, with dots travelling between them while something is going on. */
@Composable
private fun Link(active: Boolean, reached: Boolean) {
    val phase by rememberInfiniteTransition(label = "link").animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(tween(1_200, easing = LinearEasing)),
        label = "phase",
    )
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Device(Icons.phone, lit = true)
        Canvas(Modifier.weight(1f).height(16.dp).padding(horizontal = 12.dp)) {
            val dots = 6
            val lit = (phase * dots).toInt()
            repeat(dots) {
                val color = when {
                    !active -> Accent
                    it == lit -> Accent
                    else -> Track
                }
                drawCircle(color, 3.5.dp.toPx(), Offset(size.width * (it + 0.5f) / dots, size.height / 2))
            }
        }
        Device(Icons.monitor, lit = reached)
    }
}

@Composable
private fun Device(icon: ImageVector, lit: Boolean) {
    val shape = RoundedCornerShape(30.dp)
    Box(
        Modifier
            .size(96.dp)
            .background(if (lit) Selected else Background, shape)
            .border(2.dp, if (lit) Accent else Track, shape),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, null, Modifier.size(44.dp), tint = if (lit) Bright else Muted) }
}

@Composable
private fun Step(number: Int, text: String) {
    Row(
        Modifier.padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Box(Modifier.size(32.dp).background(Track, CircleShape), contentAlignment = Alignment.Center) {
            Text("$number", color = Bright, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        }
        Text(text, color = Bright, fontSize = 15.sp)
    }
}

@Composable
private fun PcRow(pc: Pc, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(24.dp))
            .background(Track)
            .clickable(role = Role.Button, onClickLabel = "Connect", onClick = onClick)
            .padding(start = 20.dp, top = 16.dp, bottom = 16.dp, end = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                pc.name,
                color = Bright,
                fontSize = 16.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Text(pc.host, color = Body, fontSize = 12.sp, fontFamily = Mono)
        }
        Box(
            Modifier.background(AccentStrong, CircleShape).padding(horizontal = 20.dp, vertical = 12.dp),
        ) { Text("Connect", color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.SemiBold) }
    }
}

@Composable
private fun ColumnScope.Approval(pairing: Pairing, onCancel: () -> Unit) {
    Text(pairing.pc.name, color = Muted, fontSize = 14.sp, modifier = Modifier.align(Alignment.CenterHorizontally))
    val code = pairing.code
    Text(
        code?.let { it.take(3) + " " + it.drop(3) } ?: "··· ···",
        color = Bright,
        fontSize = 56.sp,
        fontFamily = Mono,
        maxLines = 1,
        modifier = Modifier
            .align(Alignment.CenterHorizontally)
            .padding(vertical = 16.dp)
            .clearAndSetSemantics {
                contentDescription = code?.let { "Code ${it.toList().joinToString(" ")}" } ?: "Waiting for the code"
            },
    )
    if (code != null) {
        // Live gives up on an unanswered request after a minute.
        val left = remember(code) { Animatable(1f) }
        LaunchedEffect(code) { left.animateTo(0f, tween(60_000, easing = LinearEasing)) }
        LinearProgressIndicator(
            progress = { left.value },
            modifier = Modifier.align(Alignment.CenterHorizontally).width(200.dp).height(4.dp),
            color = Accent,
            trackColor = Track,
            drawStopIndicator = {},
        )
    }
    TextButton(onClick = onCancel, modifier = Modifier.fillMaxWidth().padding(top = 20.dp).height(48.dp)) {
        Text("Cancel", color = Bright, fontSize = 16.sp)
    }
}
