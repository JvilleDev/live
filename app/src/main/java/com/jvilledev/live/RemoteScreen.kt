package com.jvilledev.live

import android.text.format.DateUtils
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Everything about the stream on one screen: nothing here configures, it only controls. */
@Composable
fun RemoteScreen(model: RemoteViewModel) {
    val snackbar = remember { SnackbarHostState() }
    val refused = model.actionError
    LaunchedEffect(refused) {
        if (refused != null) {
            snackbar.showSnackbar(refused)
            model.dismissActionError()
        }
    }

    Box(Modifier.fillMaxSize().safeDrawingPadding()) {
        val state = model.state
        if (state == null) {
            WaitingForLive(model.connectionError, model::disconnect)
        } else {
            Deck(state, model)
        }
        SnackbarHost(snackbar, Modifier.align(Alignment.TopCenter))
    }
}

@Composable
private fun Deck(state: StudioState, model: RemoteViewModel) {
    var volumeOf by rememberSaveable { mutableStateOf<String?>(null) }
    var confirming by rememberSaveable { mutableStateOf(false) }
    // The question is void once the stream has changed by other means.
    var askedWhileStreaming by rememberSaveable { mutableStateOf(state.streaming) }

    Column(Modifier.fillMaxSize()) {
        Header(state)
        LazyVerticalGrid(
            columns = GridCells.Fixed(6),
            modifier = Modifier.weight(1f),
            contentPadding = PaddingValues(start = 24.dp, end = 24.dp, bottom = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item(span = { GridItemSpan(maxLineSpan) }) { SectionLabel("Scenes") }
            items(state.scenes, key = { it.id }, span = { GridItemSpan(3) }) { scene ->
                SceneTile(scene) { model.selectScene(scene.id) }
            }
            item(span = { GridItemSpan(maxLineSpan) }) { SectionLabel("Audio · hold for volume") }
            items(state.channels, key = { "audio:" + it.name }, span = { GridItemSpan(2) }) { channel ->
                ChannelTile(
                    channel,
                    onToggle = { model.setMuted(channel.name, !channel.muted) },
                    onHold = { volumeOf = channel.name },
                )
            }
        }
        Row(
            Modifier.padding(horizontal = 28.dp).padding(top = 16.dp, bottom = 24.dp),
            horizontalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            RecordButton(state.recordingSecs != null) { model.setRecording(state.recordingSecs == null) }
            BigButton(if (state.streaming) "Stop stream" else "Go live", Modifier.weight(1f)) {
                askedWhileStreaming = state.streaming
                confirming = true
            }
        }
    }

    state.channels.firstOrNull { it.name == volumeOf }?.let { channel ->
        VolumeSheet(channel, model) { volumeOf = null }
    }
    if (confirming && askedWhileStreaming == state.streaming) {
        ConfirmSheet(state, onConfirm = { model.setStreaming(!state.streaming) }) { confirming = false }
    }
}

@Composable
private fun Header(state: StudioState) {
    Column(Modifier.fillMaxWidth().padding(start = 24.dp, end = 24.dp, top = 32.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            val label = when {
                !state.streaming -> "Ready"
                else -> state.streamState.substringBefore(' ').replaceFirstChar { it.uppercase() }
            }
            if (state.streaming) Dot(Accent, Modifier.padding(end = 10.dp))
            Text(label, fontSize = 15.sp, modifier = Modifier.weight(1f))
            state.recordingSecs?.let {
                Dot(Accent, Modifier.padding(end = 10.dp))
                Text("Rec ", fontSize = 15.sp)
                Text(DateUtils.formatElapsedTime(it), fontSize = 15.sp, fontFamily = Mono)
            }
        }
        if (state.streaming) {
            Text(
                DateUtils.formatElapsedTime(state.uptimeSecs ?: 0),
                color = Bright,
                fontSize = 52.sp,
                fontFamily = Mono,
                maxLines = 1,
                modifier = Modifier.padding(top = 4.dp),
            )
            Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(28.dp)) {
                state.destinations.forEach { DestinationChip(it) }
            }
        } else {
            Text("Off air", color = Bright, fontSize = 40.sp, fontWeight = FontWeight.Medium)
        }
        val problem = state.streamState.takeIf { it.startsWith("error") } ?: state.error
        problem?.let { Text(it, color = Warning, fontSize = 14.sp, maxLines = 3, overflow = TextOverflow.Ellipsis) }
    }
}

@Composable
private fun DestinationChip(destination: Destination) {
    val live = destination.state == "live"
    val color = if (live) Accent else Warning
    Row(
        Modifier.semantics(mergeDescendants = true) { contentDescription = "${destination.name}: ${destination.state}" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        val mark = brand(destination.name)
        if (mark != null) {
            Icon(mark.first, null, Modifier.size(22.dp), tint = mark.second)
        } else {
            Text(destination.name, fontSize = 14.sp, color = Bright)
        }
        Dot(color)
        // Said in words too, so trouble does not depend on telling two colors apart.
        if (!live) Text(destination.state.substringBefore(' '), fontSize = 13.sp, color = color, maxLines = 1)
    }
}

@Composable
private fun Dot(color: Color, modifier: Modifier = Modifier) {
    Box(modifier.size(10.dp).background(color, CircleShape))
}

@Composable
private fun SectionLabel(text: String) {
    Text(text, color = Muted, fontSize = 14.sp, modifier = Modifier.padding(top = 20.dp))
}

@Composable
private fun SceneTile(scene: Scene, onClick: () -> Unit) {
    val shape = RoundedCornerShape(28.dp)
    Box(
        Modifier
            .height(116.dp)
            .clip(shape)
            .background(if (scene.active) Selected else Raised)
            .border(2.dp, if (scene.active) Accent else Raised, shape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { selected = scene.active }
            .padding(16.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            scene.name,
            color = Bright,
            fontSize = 18.sp,
            fontWeight = if (scene.active) FontWeight.SemiBold else FontWeight.Medium,
            textAlign = TextAlign.Center,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ChannelTile(channel: Channel, onToggle: () -> Unit, onHold: () -> Unit) {
    val icon = when {
        channel.name.contains("mic", ignoreCase = true) -> if (channel.muted) Icons.micOff else Icons.mic
        channel.muted -> Icons.speakerOff
        channel.name.equals("media", ignoreCase = true) -> Icons.media
        else -> Icons.speaker
    }
    Column(
        Modifier
            .height(112.dp)
            .clip(RoundedCornerShape(28.dp))
            .background(if (channel.muted) AccentStrong else Raised)
            .combinedClickable(
                role = Role.Switch,
                onClickLabel = if (channel.muted) "Unmute" else "Mute",
                onLongClickLabel = "Volume",
                onLongClick = onHold,
                onClick = onToggle,
            )
            .padding(8.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(icon, null, Modifier.size(32.dp), tint = Bright)
        Spacer(Modifier.height(10.dp))
        Text(
            if (channel.muted) "${channel.name} off" else channel.name,
            color = if (channel.error != null) Warning else Bright,
            fontSize = 14.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun RecordButton(recording: Boolean, onClick: () -> Unit) {
    Box(
        Modifier
            .size(64.dp)
            .clip(CircleShape)
            .background(Raised)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = if (recording) "Stop recording" else "Record" },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(20.dp).background(Accent, if (recording) RoundedCornerShape(4.dp) else CircleShape))
    }
}

@Composable
private fun BigButton(text: String, modifier: Modifier = Modifier, color: Color = AccentStrong, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        modifier = modifier.height(64.dp),
        colors = ButtonDefaults.buttonColors(containerColor = color, contentColor = Color.White),
    ) { Text(text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Sheet(onClose: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Raised,
    ) {
        Column(Modifier.fillMaxWidth().padding(start = 28.dp, end = 28.dp, bottom = 24.dp), content = content)
    }
}

@Composable
private fun VolumeSheet(channel: Channel, model: RemoteViewModel, onClose: () -> Unit) {
    // Shows the finger's value until the desktop reports a new one, or refuses it.
    var dragged by remember(channel.name, channel.gain, model.actionError) { mutableStateOf<Float?>(null) }
    val gain = dragged ?: channel.gain

    Sheet(onClose) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(channel.name, color = Bright, fontSize = 22.sp, modifier = Modifier.weight(1f))
            Text("${(gain * 100).toInt()}%", color = Bright, fontSize = 36.sp, fontFamily = Mono)
        }
        channel.error?.let { Text(it, color = Warning, fontSize = 14.sp) }
        Slider(
            value = gain.coerceIn(0f, 4f),
            onValueChange = { dragged = it },
            onValueChangeFinished = { dragged?.let { model.setGain(channel.name, it) } },
            valueRange = 0f..4f,
            colors = SliderDefaults.colors(thumbColor = Bright, activeTrackColor = Accent, inactiveTrackColor = Track),
            modifier = Modifier.padding(top = 24.dp),
        )
        BigButton("Done", Modifier.fillMaxWidth().padding(top = 32.dp), Track, onClose)
    }
}

@Composable
private fun ConfirmSheet(state: StudioState, onConfirm: () -> Unit, onClose: () -> Unit) {
    val names = state.destinations.map { it.name }
    Sheet(onClose) {
        Text(
            if (state.streaming) "Stop the stream?" else "Go live?",
            color = Bright,
            fontSize = 28.sp,
            fontWeight = FontWeight.Medium,
        )
        Text(
            when {
                !state.streaming -> "Every destination turned on in Live will start."
                names.isEmpty() -> "The stream will end."
                else -> "${names.joinToString()} will go offline."
            },
            modifier = Modifier.padding(top = 12.dp),
        )
        BigButton(if (state.streaming) "Stop stream" else "Go live", Modifier.fillMaxWidth().padding(top = 32.dp)) {
            onConfirm()
            onClose()
        }
        TextButton(onClick = onClose, modifier = Modifier.fillMaxWidth().padding(top = 12.dp).height(56.dp)) {
            Text(if (state.streaming) "Keep streaming" else "Not yet", color = Bright, fontSize = 16.sp)
        }
    }
}

@Composable
private fun WaitingForLive(problem: String?, onChangeConnection: () -> Unit) {
    Column(
        Modifier.fillMaxSize().padding(horizontal = 48.dp, vertical = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Spacer(Modifier.weight(1f))
        Icon(Icons.plug, null, Modifier.size(64.dp), tint = Muted)
        Text(
            "Waiting for Live",
            color = Bright,
            fontSize = 32.sp,
            fontWeight = FontWeight.Medium,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 40.dp, bottom = 16.dp),
        )
        Text(problem ?: "Open Live on your PC. The controls come back on their own.", textAlign = TextAlign.Center)
        Spacer(Modifier.weight(1f))
        // The only way back if the token was wrong.
        TextButton(onClick = onChangeConnection) { Text("Change connection", color = Muted) }
    }
}
