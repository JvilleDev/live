package com.jvilledev.live

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay

/** First run: pick the PC and let it say yes. Nothing to type. */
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

    Column(
        Modifier
            .fillMaxSize()
            // A glow from the top, so the empty screen has some depth.
            .background(Brush.verticalGradient(0f to Selected, 0.55f to Background))
            .safeDrawingPadding()
            .padding(horizontal = 24.dp, vertical = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        BrandRow()
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (pairing == null) Search(model) else Approval(pairing)
        }
        if (pairing == null) {
            TextButton(onClick = onUsb, modifier = Modifier.height(56.dp)) {
                Text("Use a USB cable instead", color = Body, fontSize = 15.sp)
            }
        } else {
            TextButton(onClick = model::cancelPairing, modifier = Modifier.height(56.dp)) {
                Text("Cancel", color = Bright, fontSize = 16.sp)
            }
        }
    }
}

@Composable
private fun BrandRow() {
    Row(
        Modifier.fillMaxWidth().padding(top = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            Modifier.size(36.dp).background(AccentStrong, RoundedCornerShape(11.dp)),
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.broadcast, null, Modifier.size(22.dp), tint = Color.White) }
        Text("Live Remote", color = Bright, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun Search(model: RemoteViewModel) {
    val found = model.found
    Radar(Icons.broadcast, if (found.isEmpty()) 240.dp else 180.dp)
    Title(if (found.isEmpty()) "Looking for your PC" else "Choose your PC")
    model.pairingError?.let {
        Text(it, color = Warning, textAlign = TextAlign.Center, modifier = Modifier.padding(bottom = 16.dp))
    }
    if (found.isEmpty()) {
        Column(
            Modifier
                .fillMaxWidth()
                .padding(top = 8.dp)
                .background(Raised, RoundedCornerShape(28.dp))
                .padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            Step(1, "Use the same Wi-Fi on the phone and the PC.")
            Step(2, "Open Live on your PC.")
            Step(3, "In Settings > General > Remote control, allow this network.")
        }
    } else {
        Column(Modifier.fillMaxWidth().padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            found.forEach { PcCard(it) { model.pair(it) } }
        }
    }
}

@Composable
private fun Step(number: Int, text: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        Box(Modifier.size(28.dp).background(Selected, CircleShape), contentAlignment = Alignment.Center) {
            Text("$number", color = Bright, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        }
        Text(text, Modifier.weight(1f).padding(top = 2.dp), fontSize = 15.sp, lineHeight = 22.sp)
    }
}

@Composable
private fun PcCard(pc: Pc, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(28.dp))
            .background(Raised)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Box(Modifier.size(56.dp).background(Selected, CircleShape), contentAlignment = Alignment.Center) {
            Icon(Icons.monitor, null, Modifier.size(28.dp), tint = Bright)
        }
        Column(Modifier.weight(1f)) {
            Text(
                pc.name,
                color = Bright,
                fontSize = 20.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(pc.host, color = Muted, fontSize = 13.sp, fontFamily = Mono)
        }
        Icon(Icons.chevron, null, tint = Muted)
    }
}

@Composable
private fun Approval(pairing: Pairing) {
    Radar(Icons.monitor, 240.dp)
    val code = pairing.code
    if (code == null) {
        Title("Asking ${pairing.pc.name}…")
        return
    }
    Title("Accept on your PC")
    Text("Check that ${pairing.pc.name} shows this code.", textAlign = TextAlign.Center)
    Row(
        Modifier
            .fillMaxWidth()
            .padding(top = 32.dp)
            .clearAndSetSemantics { contentDescription = "Code ${code.toList().joinToString(" ")}" },
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        code.forEachIndexed { index, digit ->
            Box(
                Modifier
                    .weight(1f)
                    // A wider gap in the middle, to read it in two halves.
                    .padding(start = if (index == 3) 8.dp else 0.dp)
                    .height(64.dp)
                    .background(Raised, RoundedCornerShape(14.dp)),
                contentAlignment = Alignment.Center,
            ) { Text("$digit", color = Bright, fontSize = 30.sp, fontFamily = Mono) }
        }
    }
}

/** Rings spreading from [icon] while the app is waiting for the network or the PC. */
@Composable
private fun Radar(icon: ImageVector, size: Dp) {
    val phase by rememberInfiniteTransition(label = "radar").animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(tween(2_800, easing = LinearEasing)),
        label = "phase",
    )
    Box(Modifier.padding(top = 16.dp).size(size), contentAlignment = Alignment.Center) {
        Canvas(Modifier.fillMaxSize()) {
            val inner = 44.dp.toPx()
            val outer = this.size.minDimension / 2
            repeat(3) {
                val t = (phase + it / 3f) % 1f
                drawCircle(Accent.copy(alpha = (1 - t) * 0.55f), inner + (outer - inner) * t, style = Stroke(2.dp.toPx()))
            }
        }
        Box(Modifier.size(88.dp).background(AccentStrong, CircleShape), contentAlignment = Alignment.Center) {
            Icon(icon, null, Modifier.size(40.dp), tint = Color.White)
        }
    }
}

@Composable
private fun Title(text: String) {
    Text(
        text,
        color = Bright,
        fontSize = 30.sp,
        lineHeight = 36.sp,
        fontWeight = FontWeight.Medium,
        textAlign = TextAlign.Center,
        modifier = Modifier.padding(top = 16.dp, bottom = 16.dp),
    )
}
