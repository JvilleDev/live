package com.jvilledev.live

import android.text.format.DateUtils
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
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
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale

private enum class Tab(val title: String, val icon: ImageVector) {
    Control("Control", Icons.grid),
    Chat("Chat", Icons.chat),
    Stats("Stats", Icons.stats),
}

/** The picture on top, always; underneath, what is being done with the stream. */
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
    // A control surface that goes dark is no use in the middle of a stream.
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }

    Box(Modifier.fillMaxSize()) {
        val state = model.state
        if (state == null) {
            Box(Modifier.safeDrawingPadding()) { WaitingForLive(model.connectionError, model::disconnect) }
        } else {
            Deck(state, model)
        }
        SnackbarHost(snackbar, Modifier.align(Alignment.TopCenter).statusBarsPadding())
    }
}

@Composable
private fun Deck(state: StudioState, model: RemoteViewModel) {
    var tab by rememberSaveable { mutableStateOf(Tab.Control) }
    var volumeOf by rememberSaveable { mutableStateOf<String?>(null) }
    var confirming by rememberSaveable { mutableStateOf(false) }
    // The question is void once the stream has changed by other means.
    var askedWhileStreaming by rememberSaveable { mutableStateOf(state.streaming) }
    val feed = model.feed

    Column(Modifier.fillMaxSize()) {
        Preview(state, feed)
        HealthStrip(state, feed.stats)
        val problem = state.streamState.takeIf { it.startsWith("error") }
            ?: state.error
            ?: state.destinations.filter { state.streaming && it.state != "live" }
                .joinToString { "${it.name}: ${it.state.substringBefore(' ')}" }
                .ifEmpty { null }
        problem?.let {
            Text(
                it,
                color = Warning,
                fontSize = 13.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 6.dp),
            )
        }
        Box(Modifier.weight(1f)) {
            when (tab) {
                Tab.Control -> Control(state, model, onVolume = { volumeOf = it }) {
                    askedWhileStreaming = state.streaming
                    confirming = true
                }
                Tab.Chat -> Chat(feed)
                Tab.Stats -> StatsTab(state, feed)
            }
        }
        NavigationBar(tab) { tab = it }
    }

    state.channels.firstOrNull { it.name == volumeOf }?.let { channel ->
        VolumeSheet(channel, model) { volumeOf = null }
    }
    if (confirming && askedWhileStreaming == state.streaming) {
        ConfirmSheet(state, onConfirm = { model.setStreaming(!state.streaming) }) { confirming = false }
    }
}

@Composable
private fun Preview(state: StudioState, feed: Feed) {
    Box(Modifier.fillMaxWidth().background(Color.Black).statusBarsPadding().aspectRatio(16f / 9f)) {
        val frame = feed.frame
        if (frame != null) {
            Image(frame, "Stream preview", Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
        } else {
            Text(
                feed.problem ?: "Waiting for the picture…",
                color = Muted,
                fontSize = 14.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.align(Alignment.Center).padding(horizontal = 32.dp),
            )
        }
        Row(Modifier.align(Alignment.TopStart).padding(10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (state.streaming) {
                Badge(
                    if (state.streamState == "live") "LIVE" else state.streamState.substringBefore(' ').uppercase(),
                    AccentStrong,
                )
                Badge(DateUtils.formatElapsedTime(state.uptimeSecs ?: 0), mono = true)
            } else {
                Badge("Off air")
            }
            state.recordingSecs?.let { Badge("REC " + DateUtils.formatElapsedTime(it), mono = true) }
        }
        feed.stats?.viewers?.let {
            Box(Modifier.align(Alignment.BottomEnd).padding(10.dp)) { Badge("$it viewers") }
        }
    }
}

@Composable
private fun Badge(text: String, color: Color = Color(0xB3000000), mono: Boolean = false) {
    Text(
        text,
        color = Color.White,
        fontSize = 13.sp,
        fontWeight = FontWeight.SemiBold,
        fontFamily = if (mono) Mono else null,
        modifier = Modifier.background(color, RoundedCornerShape(8.dp)).padding(horizontal = 9.dp, vertical = 3.dp),
    )
}

private fun bitrate(kbps: Double?) = kbps?.let { String.format(Locale.US, "%.1f Mb/s", it / 1000) }

private fun whole(value: Double?) = value?.let { String.format(Locale.US, "%.0f", it) }

private fun percent(value: Double?) = whole(value)?.let { "$it%" }

@Composable
private fun HealthStrip(state: StudioState, stats: Stats?) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp)) {
        // Off air there is no output to report, so the room goes to the PC.
        if (state.streaming) {
            Figure("Bitrate", bitrate(stats?.kbps))
            Figure("FPS", whole(stats?.fps))
            Figure("Dropped", stats?.droppedNetwork?.toString())
            Figure("PC CPU", percent(stats?.pcCpu))
        } else {
            Figure("FPS", whole(stats?.renderFps))
            Figure("CPU", percent(stats?.pcCpu))
            Figure("GPU", percent(stats?.pcGpu))
            Figure("RAM", stats?.ramUsedMb?.let { String.format(Locale.US, "%.1f GB", it / 1024) })
        }
    }
    Box(Modifier.fillMaxWidth().height(1.dp).background(Track))
}

@Composable
private fun androidx.compose.foundation.layout.RowScope.Figure(name: String, value: String?) {
    Column(Modifier.weight(1f)) {
        Text(name, color = Muted, fontSize = 11.sp)
        Text(value ?: "—", color = Bright, fontSize = 14.sp, fontFamily = Mono, maxLines = 1)
    }
}

@Composable
private fun NavigationBar(current: Tab, onSelect: (Tab) -> Unit) {
    Row(Modifier.fillMaxWidth().background(Raised).navigationBarsPadding().height(64.dp)) {
        Tab.entries.forEach { tab ->
            val on = tab == current
            Column(
                Modifier
                    .weight(1f)
                    .height(64.dp)
                    .clickable(role = Role.Tab) { onSelect(tab) }
                    .semantics { selected = on },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Icon(tab.icon, null, Modifier.size(22.dp), tint = if (on) Accent else Muted)
                Text(tab.title, color = if (on) Bright else Muted, fontSize = 12.sp)
            }
        }
    }
}

@Composable
private fun Control(state: StudioState, model: RemoteViewModel, onVolume: (String) -> Unit, onStream: () -> Unit) {
    Column(Modifier.fillMaxSize()) {
        LazyVerticalGrid(
            columns = GridCells.Fixed(3),
            modifier = Modifier.weight(1f),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(span = { GridItemSpan(maxLineSpan) }) { SectionLabel("Scenes") }
            items(state.scenes, key = { it.id }) { scene -> SceneTile(scene) { model.selectScene(scene.id) } }
            item(span = { GridItemSpan(maxLineSpan) }) { SectionLabel("Audio · hold for volume") }
            items(state.channels, key = { "audio:" + it.name }) { channel ->
                ChannelTile(
                    channel,
                    onToggle = { model.setMuted(channel.name, !channel.muted) },
                    onHold = { onVolume(channel.name) },
                )
            }
        }
        Row(
            Modifier.padding(horizontal = 16.dp).padding(top = 6.dp, bottom = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            RecordButton(state.recordingSecs != null) { model.setRecording(state.recordingSecs == null) }
            BigButton(if (state.streaming) "Stop stream" else "Go live", Modifier.weight(1f), onClick = onStream)
        }
    }
}

@Composable
private fun Chat(feed: Feed) {
    val lines = feed.chat
    if (lines.isEmpty()) {
        Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
            Text(
                when {
                    feed.problem != null -> feed.problem!!
                    feed.chatConnected -> "No messages yet."
                    else -> "Chat is not connected in Live."
                },
                color = Muted,
                textAlign = TextAlign.Center,
            )
        }
        return
    }
    val list = rememberLazyListState()
    // Reversed, so the newest stays at the bottom unless the finger has scrolled back.
    LaunchedEffect(lines.last().id) {
        if (list.firstVisibleItemIndex <= 1) list.scrollToItem(0)
    }
    LazyColumn(
        state = list,
        modifier = Modifier.fillMaxSize(),
        reverseLayout = true,
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        items(lines.asReversed(), key = { it.id }) { line ->
            val color = authorColor(line.color)
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(color = color, fontWeight = FontWeight.SemiBold)) { append(line.author) }
                    append("  ")
                    append(line.text)
                },
                color = Bright,
                fontSize = 15.sp,
            )
        }
    }
}

/** The color the person chose, lightened when it would be lost on the dark background. */
private fun authorColor(hex: String?): Color {
    val value = hex?.removePrefix("#")?.takeIf { it.length == 6 }?.toLongOrNull(16) ?: return Accent
    val color = Color(0xFF000000 or value)
    val luminance = 0.2126f * color.red + 0.7152f * color.green + 0.0722f * color.blue
    if (luminance >= 0.45f) return color
    fun lift(channel: Float) = channel + (1 - channel) * 0.5f
    return Color(lift(color.red), lift(color.green), lift(color.blue))
}

@Composable
private fun StatsTab(state: StudioState, feed: Feed) {
    val stats = feed.stats
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 8.dp)) {
        feed.problem?.let { Text(it, color = Warning, fontSize = 13.sp) }
        SectionLabel("PC")
        Meter("CPU", percent(stats?.pcCpu), stats?.pcCpu?.div(100))
        Meter("GPU", percent(stats?.pcGpu), stats?.pcGpu?.div(100))
        val used = stats?.ramUsedMb
        val total = stats?.ramTotalMb?.takeIf { it > 0 }
        Meter(
            "Memory",
            if (used != null && total != null) String.format(Locale.US, "%.1f / %.0f GB", used / 1024, total / 1024) else null,
            if (used != null && total != null) used / total else null,
        )
        SectionLabel("Stream")
        Tiles(
            "Render FPS" to whole(stats?.renderFps),
            "Output" to bitrate(stats?.kbps),
            "Output FPS" to whole(stats?.fps),
            "Dropped (network)" to stats?.droppedNetwork?.toString(),
            "Dropped (encoder)" to stats?.droppedEncoder?.toString(),
            "Live CPU" to percent(stats?.liveCpu),
            "Live memory" to whole(stats?.liveRamMb)?.let { "$it MB" },
        )
        if (state.destinations.isNotEmpty()) {
            SectionLabel("Destinations")
            state.destinations.forEach { DestinationRow(it, state.streaming) }
        }
    }
}

@Composable
private fun Meter(name: String, value: String?, fraction: Double?) {
    Column(Modifier.padding(top = 12.dp)) {
        Row {
            Text(name, fontSize = 14.sp, modifier = Modifier.weight(1f))
            Text(value ?: "—", color = Bright, fontSize = 14.sp, fontFamily = Mono)
        }
        LinearProgressIndicator(
            progress = { fraction?.toFloat()?.coerceIn(0f, 1f) ?: 0f },
            modifier = Modifier.fillMaxWidth().padding(top = 8.dp).height(6.dp),
            color = Accent,
            trackColor = Track,
            drawStopIndicator = {},
        )
    }
}

@Composable
private fun Tiles(vararg figures: Pair<String, String?>) {
    Column(Modifier.padding(top = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        figures.toList().chunked(2).forEach { pair ->
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                pair.forEach { (name, value) ->
                    Column(Modifier.weight(1f).background(Raised, RoundedCornerShape(16.dp)).padding(14.dp)) {
                        Text(name, color = Muted, fontSize = 12.sp)
                        Text(value ?: "—", color = Bright, fontSize = 19.sp, fontFamily = Mono, maxLines = 1)
                    }
                }
            }
        }
    }
}

@Composable
private fun DestinationRow(destination: Destination, streaming: Boolean) {
    Row(
        Modifier.fillMaxWidth().padding(top = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        brand(destination.name)?.let { Icon(it.first, null, Modifier.size(22.dp), tint = it.second) }
        Text(destination.name, color = Bright, modifier = Modifier.weight(1f))
        Text(
            destination.state.substringBefore(' '),
            color = if (streaming && destination.state != "live") Warning else Muted,
            fontSize = 14.sp,
        )
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(text, color = Muted, fontSize = 12.sp, modifier = Modifier.padding(top = 10.dp))
}

@Composable
private fun SceneTile(scene: Scene, onClick: () -> Unit) {
    val shape = RoundedCornerShape(16.dp)
    Box(
        Modifier
            .height(56.dp)
            .clip(shape)
            .background(if (scene.active) Selected else Raised)
            .border(2.dp, if (scene.active) Accent else Raised, shape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { selected = scene.active }
            .padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            scene.name,
            color = Bright,
            fontSize = 13.sp,
            lineHeight = 15.sp,
            fontWeight = if (scene.active) FontWeight.SemiBold else FontWeight.Normal,
            textAlign = TextAlign.Center,
            maxLines = 2,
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
    Row(
        Modifier
            .height(56.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(if (channel.muted) AccentStrong else Raised)
            .combinedClickable(
                role = Role.Switch,
                onClickLabel = if (channel.muted) "Unmute" else "Mute",
                onLongClickLabel = "Volume",
                onLongClick = onHold,
                onClick = onToggle,
            )
            .semantics { contentDescription = if (channel.muted) "${channel.name}, muted" else channel.name }
            .padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        Icon(icon, null, Modifier.size(20.dp), tint = Bright)
        Text(
            channel.name,
            color = if (channel.error != null) Warning else Bright,
            fontSize = 13.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun RecordButton(recording: Boolean, onClick: () -> Unit) {
    Box(
        Modifier
            .size(56.dp)
            .clip(CircleShape)
            .background(Raised)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = if (recording) "Stop recording" else "Record" },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(18.dp).background(Accent, if (recording) RoundedCornerShape(4.dp) else CircleShape))
    }
}

@Composable
private fun BigButton(text: String, modifier: Modifier = Modifier, color: Color = AccentStrong, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        modifier = modifier.height(56.dp),
        colors = ButtonDefaults.buttonColors(containerColor = color, contentColor = Color.White),
    ) { Text(text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold) }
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
