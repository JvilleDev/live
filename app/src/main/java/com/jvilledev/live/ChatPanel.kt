package com.jvilledev.live

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog

/** The stream's chat: reading it, writing in it, and moderating a line by tapping it. */
@Composable
internal fun ChatPanel(model: RemoteViewModel, inset: Dp = 20.dp) {
    val feed = model.feed
    val focus = remember { FocusRequester() }
    var replying by remember { mutableStateOf(0) }
    var asking by remember { mutableStateOf<Sure?>(null) }
    var channelOpen by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize()) {
        val channel = feed.channel
        if (channel != null) ChannelBar(channel, inset) { channelOpen = true }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            Lines(
                model,
                inset,
                onReply = { line ->
                    model.draft = answering(line.author, model.draft)
                    model.chatTo = line.platform ?: "Twitch"
                    replying++
                },
                ask = { asking = it },
            )
        }
        // Where what is typed goes; only worth asking once there is more than one place.
        if (feed.targets.size > 1) TargetPicker(model, inset)
        if (chatTarget(feed.targets, model.chatTo) != null) {
            Composer(model, inset, focus)
            LaunchedEffect(replying) {
                if (replying > 0) focus.requestFocus()
            }
        } else if (feed.chatConnected) {
            Text(
                "To write here, connect this channel's Twitch account on the PC.",
                color = Muted,
                fontSize = 12.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().padding(horizontal = inset, vertical = 8.dp),
            )
        }
    }
    val channel = feed.channel
    if (channelOpen && channel != null) ChannelDialog(model, channel, ask = { asking = it }) { channelOpen = false }
    // Last, so that it opens over the dialog that asked.
    asking?.let { sure ->
        AlertDialog(
            onDismissRequest = { asking = null },
            containerColor = Raised,
            title = { Text(sure.title, color = Bright) },
            text = { Text(sure.text) },
            confirmButton = {
                TextButton(onClick = {
                    model.moderate(sure.request)
                    asking = null
                }) { Text(sure.confirm, color = Accent) }
            },
            dismissButton = { TextButton(onClick = { asking = null }) { Text("Cancel", color = Bright) } },
        )
    }
}

/** Something asked once more before doing it. */
private data class Sure(val title: String, val text: String, val confirm: String, val request: Moderation)

@Composable
private fun Lines(model: RemoteViewModel, inset: Dp, onReply: (ChatLine) -> Unit, ask: (Sure) -> Unit) {
    val feed = model.feed
    val lines = feed.chat
    if (lines.isEmpty()) {
        Box(Modifier.fillMaxSize().padding(horizontal = 32.dp), contentAlignment = Alignment.Center) {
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
        contentPadding = PaddingValues(vertical = 6.dp),
    ) {
        // Lines are marked only once there is more than one place they come from.
        val mixed = lines.any { it.platform != null }
        items(lines.asReversed(), key = { it.id }) { line -> Line(model, line, mixed, inset, onReply, ask) }
    }
}

private const val MARK = "platform"

/** Sent to the viewer who is warned, so in the language of the channel. The same as on the PC. */
private val Warnings = listOf("Sin spam, por favor", "Respeta a los dem\u00e1s", "Sigue las reglas del chat")

private val Timeouts = listOf("1m" to 60, "10m" to 600, "1h" to 3_600, "24h" to 86_400)

@Composable
private fun Line(model: RemoteViewModel, line: ChatLine, mixed: Boolean, inset: Dp, onReply: (ChatLine) -> Unit, ask: (Sure) -> Unit) {
    val feed = model.feed
    var open by remember { mutableStateOf(false) }
    var warning by remember { mutableStateOf(false) }
    // Nobody moderates the channel's owner.
    val moderable = feed.canModerate && !line.broadcaster
    val delete = moderable && line.messageId != null
    val user = line.userId.takeIf { moderable }
    val source = line.platform ?: "Twitch"
    val canReply = feed.targets.any { it.platform == source && it.blocked == null }
    val platform = if (mixed) line.platform ?: "Twitch" else null
    val mark = platform?.let(::brand)
    Box {
        Text(
            buildAnnotatedString {
                if (platform != null) {
                    if (mark != null) appendInlineContent(MARK, platform) else append(platform)
                    append(" ")
                }
                withStyle(SpanStyle(color = authorColor(line.color), fontWeight = FontWeight.SemiBold)) { append(line.author) }
                append("  ")
                append(line.text)
            },
            color = Bright,
            fontSize = 15.sp,
            inlineContent = mark?.let { (image, color) ->
                mapOf(MARK to InlineTextContent(Placeholder(14.sp, 14.sp, PlaceholderVerticalAlign.TextCenter)) {
                    Icon(image, contentDescription = platform, tint = color, modifier = Modifier.fillMaxSize())
                })
            }.orEmpty(),
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = canReply || line.platform != null || delete || user != null, onClickLabel = "Message options") {
                    warning = false
                    open = true
                }
                .padding(horizontal = inset, vertical = 6.dp),
        )
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, containerColor = Raised) {
            @Composable
            fun Choice(text: String, onClick: () -> Unit) = DropdownMenuItem(
                text = { Text(text) },
                onClick = {
                    open = false
                    onClick()
                },
            )
            if (warning && user != null) {
                Heading("Warn ${line.author}")
                Warnings.forEach { reason -> Choice(reason) { model.moderate(Moderation("warn", userId = user, reason = reason)) } }
                return@DropdownMenu
            }
            Heading(listOfNotNull(line.author, platform).joinToString(" \u00b7 "))
            if (canReply) Choice("Reply") { onReply(line) } else Heading("Replying on $source is not available yet")
            if (delete) Choice("Delete message") { model.moderate(Moderation("delete", messageId = line.messageId)) }
            if (user == null) return@DropdownMenu
            Row(Modifier.padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Time out", color = Body, fontSize = 14.sp, modifier = Modifier.padding(end = 4.dp))
                Timeouts.forEach { (label, seconds) ->
                    TextButton(
                        onClick = {
                            open = false
                            model.moderate(Moderation("timeout", userId = user, seconds = seconds))
                        },
                        contentPadding = PaddingValues(horizontal = 6.dp),
                        modifier = Modifier.widthIn(min = 44.dp),
                    ) { Text(label, color = Bright, fontSize = 14.sp) }
                }
            }
            Choice("Ban\u2026") {
                ask(Sure("Ban ${line.author}?", "They will not be able to write in your chat until you unban them.", "Ban", Moderation("ban", userId = user)))
            }
            // Stays open, to show the reasons.
            DropdownMenuItem(text = { Text("Warn\u2026") }, onClick = { warning = true })
            HorizontalDivider(color = Track)
            if (line.moderator) {
                Choice("Remove moderator\u2026") {
                    ask(Sure("Remove moderator?", "${line.author} will no longer moderate your chat.", "Remove", Moderation("unmod", userId = user)))
                }
            } else {
                Choice("Make moderator\u2026") {
                    ask(Sure("Make moderator?", "${line.author} will be able to moderate your chat.", "Make moderator", Moderation("mod", userId = user)))
                }
            }
            Choice(if (line.vip) "Remove VIP" else "Add VIP") { model.moderate(Moderation(if (line.vip) "unvip" else "vip", userId = user)) }
            Choice("Shoutout") { model.moderate(Moderation("shoutout", userId = user)) }
        }
    }
}

@Composable
private fun TargetPicker(model: RemoteViewModel, inset: Dp) {
    val targets = model.feed.targets
    val to = chatTarget(targets, model.chatTo)
    Column(Modifier.fillMaxWidth().padding(horizontal = inset)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Write in", color = Muted, fontSize = 12.sp)
            targets.forEach { target ->
                TextButton(onClick = { model.chatTo = target.platform }, enabled = target.blocked == null) {
                    Text(
                        target.platform,
                        color = when {
                            target.blocked != null -> Muted
                            target.platform == to -> Accent
                            else -> Bright
                        },
                        fontWeight = if (target.platform == to) FontWeight.SemiBold else null,
                        fontSize = 13.sp,
                    )
                }
            }
        }
        // A phone has no hover, so why one is off is written out.
        targets.filter { it.blocked != null }.forEach { Text("${it.platform}: ${it.blocked}", color = Muted, fontSize = 11.sp) }
    }
}

@Composable
private fun Heading(text: String) {
    Text(text, color = Muted, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
}

/** How the chat is restricted now, and the way to what moderates all of it. */
@Composable
private fun ChannelBar(channel: FeedMessage.Channel, inset: Dp, onOpen: () -> Unit) {
    val on = listOfNotNull("Shield Mode".takeIf { channel.shield == true }) + channel.modes.orEmpty().sorted().map { it.title }
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button, onClickLabel = "Moderate the chat", onClick = onOpen)
            .padding(horizontal = inset, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            on.joinToString(" \u00b7 ").ifEmpty { "Anyone can chat" },
            color = if (on.isEmpty()) Muted else Warning,
            fontSize = 12.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text("Moderate", color = Accent, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** Over everything, so that it fits with the phone either way up. */
@Composable
private fun ChannelDialog(model: RemoteViewModel, channel: FeedMessage.Channel, ask: (Sure) -> Unit, onClose: () -> Unit) {
    Dialog(onDismissRequest = onClose) {
        Column(
            Modifier
                .fillMaxWidth()
                .background(Raised, RoundedCornerShape(28.dp))
                .verticalScroll(rememberScrollState())
                .padding(24.dp),
        ) {
            Text("Moderate chat", color = Bright, fontSize = 22.sp, fontWeight = FontWeight.Medium)
            // Each switch shows what Twitch says, so it moves once Twitch has done it.
            channel.modes?.let { modes ->
                ChatMode.entries.forEach { mode ->
                    Toggle(mode.title, mode in modes) { model.moderate(Moderation(mode.wire, on = it)) }
                }
            }
            channel.shield?.let { shield -> Toggle("Shield Mode", shield) { model.moderate(Moderation("shield", on = it)) } }
            TextButton(
                onClick = { ask(Sure("Clear the chat?", "Every message is removed for everyone.", "Clear", Moderation("clear"))) },
                modifier = Modifier.padding(top = 8.dp),
            ) { Text("Clear chat\u2026", color = Accent) }
            channel.banned?.let { banned ->
                Text("Banned and timed out (${banned.size})", color = Muted, fontSize = 12.sp, modifier = Modifier.padding(top = 12.dp))
                if (banned.isEmpty()) Text("Nobody is banned.", fontSize = 14.sp, modifier = Modifier.padding(top = 8.dp))
                banned.forEach { person ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(person.name, color = Bright, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                        TextButton(onClick = { model.moderate(Moderation("unban", userId = person.userId)) }) {
                            Text(if (person.timedOut) "End timeout" else "Unban", color = Accent)
                        }
                    }
                }
            }
            TextButton(onClick = onClose, modifier = Modifier.align(Alignment.End).padding(top = 8.dp)) { Text("Done", color = Bright) }
        }
    }
}

@Composable
private fun Toggle(title: String, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().height(52.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, color = Bright, fontSize = 15.sp, modifier = Modifier.weight(1f))
        Switch(
            checked = on,
            onCheckedChange = onChange,
            colors = SwitchDefaults.colors(checkedTrackColor = AccentStrong, checkedThumbColor = Color.White),
            modifier = Modifier.semantics { contentDescription = title },
        )
    }
}

@Composable
private fun Composer(model: RemoteViewModel, inset: Dp, focus: FocusRequester) {
    // The model holds the text; this adds where the cursor is, at the end after a reply fills it in.
    var field by remember { mutableStateOf(TextFieldValue(model.draft, TextRange(model.draft.length))) }
    if (field.text != model.draft) field = TextFieldValue(model.draft, TextRange(model.draft.length))
    val ready = model.draft.isNotBlank()
    Row(
        Modifier.fillMaxWidth().padding(horizontal = (inset - 8.dp).coerceAtLeast(0.dp), vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        BasicTextField(
            value = field,
            onValueChange = {
                if (it.text.length <= CHAT_MAX) {
                    field = it
                    model.draft = it.text
                }
            },
            modifier = Modifier.weight(1f).focusRequester(focus).semantics { contentDescription = "Message" },
            textStyle = TextStyle(color = Bright, fontSize = 15.sp),
            cursorBrush = SolidColor(Accent),
            maxLines = 3,
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Send),
            keyboardActions = KeyboardActions(onSend = { model.sendChat() }),
            decorationBox = { inner ->
                Box(Modifier.background(Raised, RoundedCornerShape(22.dp)).padding(horizontal = 16.dp, vertical = 12.dp)) {
                    if (field.text.isEmpty()) Text("Send a message", color = Muted, fontSize = 15.sp)
                    inner()
                }
            },
        )
        Box(
            Modifier
                .size(44.dp)
                .clip(CircleShape)
                .background(if (ready) AccentStrong else Track)
                .clickable(enabled = ready, role = Role.Button, onClick = model::sendChat)
                .semantics { contentDescription = "Send message" },
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.send, null, Modifier.size(20.dp), tint = if (ready) Color.White else Muted)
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
