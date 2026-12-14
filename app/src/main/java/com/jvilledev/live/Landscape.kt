package com.jvilledev.live

import android.app.Activity
import android.text.format.DateUtils
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.lerp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

/** The panels of the right column. Scenes are not among them: on its side they are always up. */
private val Panels = listOf(Tab.Audio, Tab.Sources, Tab.Chat, Tab.Stats)

/** Room kept under the scenes for two rows of them, whatever the screen. */
private val SceneRows = 128.dp

/**
 * The phone on its side: a rail that picks the right column and starts or stops the stream, the
 * picture with every scene under it, and the panel.
 */
@Composable
fun LandscapeDeck(state: StudioState, model: RemoteViewModel, tab: Tab, onTab: (Tab) -> Unit, onStream: () -> Unit) {
    FullScreen()
    val panel = if (tab in Panels) tab else Tab.Audio
    Row(Modifier.fillMaxSize()) {
        Rail(state, model, panel, onTab, onStream)
        Row(
            Modifier
                .weight(1f)
                .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.End))
                .padding(start = 8.dp, end = 12.dp, top = 12.dp, bottom = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Stage(state, model, Modifier.weight(1f))
            Column(Modifier.width(300.dp).fillMaxHeight()) {
                HealthStrip(state, model.feed.stats, inset = 4.dp, gap = 4.dp)
                Problem(state, inset = 4.dp)
                Box(Modifier.weight(1f).padding(top = 8.dp)) {
                    TabContent(panel, state, model, inset = 0.dp)
                }
            }
        }
    }
}

/** The system's bars take height there is none to spare; a swipe from the edge shows them. */
@Composable
private fun FullScreen() {
    val view = LocalView.current
    DisposableEffect(view) {
        val window = (view.context as? Activity)?.window
        val bars = window?.let { WindowCompat.getInsetsController(it, view) }
        bars?.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        bars?.hide(WindowInsetsCompat.Type.systemBars())
        onDispose { bars?.show(WindowInsetsCompat.Type.systemBars()) }
    }
}

@Composable
private fun Rail(state: StudioState, model: RemoteViewModel, current: Tab, onTab: (Tab) -> Unit, onStream: () -> Unit) {
    Column(
        Modifier
            .fillMaxHeight()
            .background(Raised)
            .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Start))
            .width(72.dp)
            .padding(top = 12.dp, bottom = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Panels.forEach { tab ->
                val on = tab == current
                Column(
                    Modifier
                        .size(64.dp, 54.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .background(if (on) Selected else Color.Transparent)
                        .clickable(role = Role.Tab) { onTab(tab) }
                        .semantics { selected = on },
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Icon(tab.icon, null, Modifier.size(22.dp), tint = if (on) Accent else Muted)
                    Text(tab.title, color = if (on) Bright else Muted, fontSize = 11.sp, maxLines = 1)
                }
            }
        }
        val recording = state.recordingSecs != null
        RecordButton(recording, Track) { model.setRecording(!recording) }
        Column(
            Modifier
                .size(64.dp)
                .clip(RoundedCornerShape(18.dp))
                .background(AccentStrong)
                .clickable(role = Role.Button, onClick = onStream)
                .semantics { contentDescription = if (state.streaming) "Stop stream" else "Go live" },
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Icon(Icons.broadcast, null, Modifier.size(22.dp), tint = Color.White)
            Text(
                if (state.streaming) "Stop" else "Go live",
                color = Color.White,
                fontSize = 12.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
            )
        }
    }
}

/** What is on air, with the scenes within reach under it. */
@Composable
private fun Stage(state: StudioState, model: RemoteViewModel, modifier: Modifier) {
    val studio = state.studioMode && state.studioReady
    val feed = model.feed
    BoxWithConstraints(modifier.fillMaxHeight()) {
        // Short screens give up some of the picture rather than the scenes.
        val tallest = (maxHeight - SceneRows).coerceAtLeast(96.dp)
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Screen(state, model, Modifier.fillMaxWidth().heightIn(max = tallest))
            LazyVerticalGrid(
                columns = GridCells.Fixed(4),
                modifier = Modifier.weight(1f),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(state.scenes, key = { it.id }) { scene ->
                    SceneTile(scene, next = studio && scene.id == state.editSceneId, height = 56.dp) {
                        if (studio) model.previewScene(scene.id) else model.selectScene(scene.id)
                    }
                }
            }
        }
    }
}

/**
 * The picture, or in studio mode the two of them and the button between them. One size for both, and
 * the badges and the switch stay where they are, so that turning it on moves nothing else.
 */
@Composable
private fun Screen(state: StudioState, model: RemoteViewModel, modifier: Modifier) {
    val studio = state.studioMode && state.studioReady
    val feed = model.feed
    val open = studioProgress(studio)
    Box(modifier.aspectRatio(16f / 9f).clip(RoundedCornerShape(14.dp)).background(Color.Black)) {
        StudioStage(open, feed, margin = 8.dp, gap = 6.dp, top = 36.dp, bottom = 60.dp, corner = 10.dp)
        Box(Modifier.align(Alignment.TopStart).padding(10.dp)) { AirBadges(state) }
        Viewers(feed, Modifier.align(Alignment.TopEnd).padding(10.dp))
        if (state.studioReady) {
            Row(
                Modifier.align(Alignment.BottomStart).fillMaxWidth().padding(8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    Modifier.size(136.dp, 48.dp).background(Color(0xCC1E1F22), RoundedCornerShape(14.dp)),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                ) {
                    Text("Studio", color = Bright, fontSize = 14.sp)
                    Switch(
                        checked = studio,
                        onCheckedChange = model::setStudioMode,
                        colors = SwitchDefaults.colors(checkedTrackColor = AccentStrong, checkedThumbColor = Color.White),
                        modifier = Modifier.semantics { contentDescription = "Studio mode" },
                    )
                }
                // Rises from under the edge of the picture, and goes back there.
                if (open > 0f) {
                    Button(
                        onClick = model::transition,
                        enabled = studio,
                        colors = ButtonDefaults.buttonColors(containerColor = AccentStrong, contentColor = Color.White),
                        shape = RoundedCornerShape(14.dp),
                        modifier = Modifier.weight(1f).height(48.dp).offset(y = 56.dp * (1f - open)),
                    ) { Text("Transition", fontSize = 16.sp, fontWeight = FontWeight.SemiBold) }
                }
            }
        }
    }
}

/** Whether it is on air and for how long, and the recording's clock. */
@Composable
private fun AirBadges(state: StudioState) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        when {
            !state.streaming -> Badge("Off air")
            state.streamState == "live" -> Badge("LIVE", AccentStrong)
            else -> Badge(state.streamState.substringBefore(' ').uppercase(), AccentStrong)
        }
        if (state.streaming) Badge(DateUtils.formatElapsedTime(state.uptimeSecs ?: 0), mono = true)
        state.recordingSecs?.let { Badge("REC " + DateUtils.formatElapsedTime(it), mono = true) }
    }
}

@Composable
private fun Viewers(feed: Feed, modifier: Modifier) {
    feed.stats?.viewers?.let { Box(modifier) { Badge("$it viewers") } }
}

/** How far into studio mode the picture is, from 0 to 1. */
@Composable
internal fun studioProgress(studio: Boolean): Float {
    val open by animateFloatAsState(if (studio) 1f else 0f, tween(350, easing = FastOutSlowInEasing), label = "studio")
    return open
}

/**
 * What fills the picture's area. Entering studio mode, what is on air shrinks into the right half as
 * the preview slides in from the left; leaving it does the same backwards.
 */
@Composable
internal fun StudioStage(open: Float, feed: Feed, margin: Dp, gap: Dp, top: Dp, bottom: Dp, corner: Dp) {
    BoxWithConstraints(Modifier.fillMaxSize().clipToBounds()) {
        val width = (maxWidth - margin * 2 - gap) / 2
        val height = width * 9f / 16f
        val y = top + (maxHeight - top - bottom - height) / 2
        if (open > 0f) {
            // Kept while it slides away, after Live has stopped sending it.
            val kept = remember { arrayOfNulls<ImageBitmap>(1) }
            feed.nextFrame?.let { kept[0] = it }
            Shot(
                kept[0],
                "Preview",
                Modifier.offset(lerp(-width, margin, open), y).size(width, height),
                Warning,
                open,
                corner,
            )
        }
        val frame = feed.frame
        Shot(
            frame,
            "Program",
            Modifier
                .offset(lerp(0.dp, margin + width + gap, open), lerp(0.dp, y, open))
                .size(lerp(maxWidth, width, open), lerp(maxHeight, height, open)),
            Accent,
            open,
            corner,
        )
        if (frame == null && open == 0f) {
            Text(
                feed.problem ?: "Waiting for the picture…",
                color = Muted,
                fontSize = 14.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.align(Alignment.Center).padding(horizontal = 32.dp),
            )
        }
    }
}

/** One picture; its frame and name come with studio mode. */
@Composable
private fun Shot(frame: ImageBitmap?, label: String, modifier: Modifier, color: Color, open: Float, corner: Dp) {
    val shape = RoundedCornerShape(corner * open)
    val edge = if (open > 0f) Modifier.border(2.dp * open, color, shape) else Modifier
    Box(modifier.clip(shape).background(Color.Black).then(edge)) {
        if (frame != null) Image(frame, label, Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
        if (open > 0f) Box(Modifier.align(Alignment.TopStart).padding(6.dp)) { Badge(label) }
    }
}

/** A dialog in the middle: a sheet from the bottom would cover all there is of a sideways screen. */
@Composable
fun ConfirmDialog(state: StudioState, onConfirm: () -> Unit, onClose: () -> Unit) {
    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier
                .width(400.dp)
                .background(Raised, RoundedCornerShape(28.dp))
                .verticalScroll(rememberScrollState())
                .padding(start = 28.dp, end = 28.dp, top = 24.dp, bottom = 20.dp),
        ) {
            Text(confirmTitle(state), color = Bright, fontSize = 26.sp, fontWeight = FontWeight.Medium)
            Text(confirmText(state), modifier = Modifier.padding(top = 10.dp))
            Row(Modifier.padding(top = 28.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                TextButton(onClick = onClose, modifier = Modifier.weight(1f).height(56.dp)) {
                    Text(if (state.streaming) "Keep streaming" else "Not yet", color = Bright, fontSize = 16.sp)
                }
                Button(
                    onClick = {
                        onConfirm()
                        onClose()
                    },
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(containerColor = AccentStrong, contentColor = Color.White),
                    modifier = Modifier.weight(1f).height(56.dp),
                ) {
                    Text(if (state.streaming) "Stop stream" else "Go live", fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}
