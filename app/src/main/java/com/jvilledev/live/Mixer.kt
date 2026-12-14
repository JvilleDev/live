package com.jvilledev.live

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import kotlin.math.log10
import kotlin.math.pow
import kotlin.math.roundToInt

// The same scale as the faders on the desktop: the bottom is silence.
const val FLOOR_DB = -60f
const val MAX_DB = 12f

fun gainToDb(gain: Float): Float = (20f * log10(gain.coerceAtLeast(1e-5f))).coerceIn(FLOOR_DB, MAX_DB)

fun dbToGain(db: Float): Float = if (db <= FLOOR_DB) 0f else 10f.pow(db / 20f)

// The meter's zones and fall speed, as on the desktop.
private const val METER_TOP_DB = 0f
private val Zones = listOf(
    Triple(FLOOR_DB, -20f, Color(0xFF3FB950)),
    Triple(-20f, -9f, Color(0xFFD29922)),
    Triple(-9f, METER_TOP_DB, Accent),
)
private const val FALL_DB_PER_S = 30f

/** How long the bar takes to get from [shown] to [target]: it rises at once and falls steadily. */
fun meterMillis(shown: Float, target: Float): Int =
    if (target >= shown) 60 else ((shown - target) / FALL_DB_PER_S * 1000).roundToInt()

@Composable
fun AudioTab(state: StudioState, model: RemoteViewModel, inset: Dp = 12.dp) {
    if (state.channels.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Text("No audio channels.", color = Muted) }
        return
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // Narrower in a small column, so four channels fit without scrolling.
        val count = state.channels.size
        val width = ((maxWidth - inset * 2 - 8.dp * (count - 1)) / count).coerceIn(66.dp, 82.dp)
        Row(
            Modifier.fillMaxSize().horizontalScroll(rememberScrollState()).padding(horizontal = inset, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            state.channels.forEach { channel -> Strip(channel, model, width) }
        }
    }
}

@Composable
private fun Strip(channel: Channel, model: RemoteViewModel, width: Dp) {
    // Shows the finger's value until the desktop reports a new one, or refuses it.
    var dragged by remember(channel.name, channel.gain, model.actionError) { mutableStateOf<Float?>(null) }
    val db = dragged ?: gainToDb(channel.gain)

    Column(
        Modifier.width(width).fillMaxHeight().background(Raised, RoundedCornerShape(16.dp)).padding(vertical = 10.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            channel.name,
            color = if (channel.error != null) Warning else Bright,
            fontSize = if (width < 76.dp) 11.sp else 13.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(horizontal = 3.dp),
        )
        Text(
            if (db <= FLOOR_DB) "-∞" else String.format(Locale.US, "%+d dB", db.roundToInt()),
            color = Muted,
            fontSize = 12.sp,
            fontFamily = Mono,
        )
        Row(
            Modifier.weight(1f).padding(vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            // Read here, so ten messages a second redraw only the meters.
            Meter { if (channel.muted) FLOOR_DB else model.feed.levels[channel.name] ?: FLOOR_DB }
            Fader(channel.name, db, channel.muted, Modifier) { next ->
                dragged = next
                model.setGain(channel.name, dbToGain(next))
            }
        }
        val icon = when {
            channel.name.contains("mic", ignoreCase = true) -> if (channel.muted) Icons.micOff else Icons.mic
            channel.muted -> Icons.speakerOff
            else -> Icons.speaker
        }
        Box(
            Modifier
                .size(56.dp, 48.dp)
                .clip(RoundedCornerShape(12.dp))
                .background(if (channel.muted) AccentStrong else Track)
                .clickable(role = Role.Switch) { model.setMuted(channel.name, !channel.muted) }
                .semantics { contentDescription = (if (channel.muted) "Unmute " else "Mute ") + channel.name },
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, null, Modifier.size(20.dp), tint = Bright)
        }
    }
}

/** The channel's sound right now, apart from where its fader is. */
@Composable
private fun Meter(peakDb: () -> Float) {
    val target = peakDb().coerceIn(FLOOR_DB, METER_TOP_DB)
    val shown = remember { Animatable(FLOOR_DB) }
    LaunchedEffect(target) {
        shown.animateTo(target, tween(meterMillis(shown.value, target), easing = LinearEasing))
    }
    Canvas(Modifier.width(10.dp).fillMaxHeight()) {
        fun y(db: Float) = size.height * (db / FLOOR_DB)
        fun band(low: Float, high: Float, color: Color) =
            drawRect(color, Offset(0f, y(high)), Size(size.width, y(low) - y(high)))
        for ((low, high, color) in Zones) {
            band(low, high, color.copy(alpha = 0.18f))
            if (shown.value > low) band(low, minOf(shown.value, high), color)
        }
        // A line every 6 dB.
        for (step in 1 until 10) {
            drawRect(Color.Black.copy(alpha = 0.6f), Offset(0f, y(-6f * step)), Size(size.width, 1.dp.toPx()))
        }
    }
}

/** Moves only by dragging, from where it is: a stray tap never jumps the level on air. */
@Composable
private fun Fader(name: String, db: Float, muted: Boolean, modifier: Modifier, onChange: (Float) -> Unit) {
    val range = MAX_DB - FLOOR_DB
    val current by rememberUpdatedState(db)
    val change by rememberUpdatedState(onChange)
    BoxWithConstraints(
        modifier
            .width(52.dp)
            .fillMaxHeight()
            .pointerInput(name) {
                val knob = 28.dp.toPx()
                var position = 0f
                detectVerticalDragGestures(onDragStart = { position = current }) { pointer, delta ->
                    pointer.consume()
                    position = (position - delta / (size.height - knob) * range).coerceIn(FLOOR_DB, MAX_DB)
                    change(position)
                }
            }
            .semantics {
                contentDescription = "$name volume"
                progressBarRangeInfo = ProgressBarRangeInfo(db, FLOOR_DB..MAX_DB)
                setProgress { change(it.coerceIn(FLOOR_DB, MAX_DB)); true }
            },
        contentAlignment = Alignment.BottomCenter,
    ) {
        val travel = maxHeight - 28.dp
        val filled = travel * ((db - FLOOR_DB) / range)
        Box(Modifier.width(6.dp).fillMaxHeight().background(Track, RoundedCornerShape(3.dp)))
        Box(Modifier.width(6.dp).height(filled + 14.dp).background(if (muted) Muted else Accent, RoundedCornerShape(3.dp)))
        Box(Modifier.offset(y = -filled).size(44.dp, 28.dp).background(Bright, RoundedCornerShape(8.dp)), Alignment.Center) {
            Box(Modifier.size(24.dp, 2.dp).background(Track))
        }
    }
}
