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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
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
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** The stream's chat: reading it, writing in it, and acting on a line by tapping it. */
@Composable
internal fun ChatPanel(model: RemoteViewModel, inset: Dp = 20.dp) {
    val feed = model.feed
    val focus = remember { FocusRequester() }
    var replying by remember { mutableStateOf(0) }
    var banning by remember { mutableStateOf<ChatLine?>(null) }
    Column(Modifier.fillMaxSize()) {
        Box(Modifier.weight(1f).fillMaxWidth()) {
            Lines(
                model,
                inset,
                onReply = { line ->
                    val rest = model.draft.replace(Regex("^@\\S+\\s*"), "")
                    model.draft = "@${line.author} $rest"
                    replying++
                },
                onBan = { banning = it },
            )
        }
        if (feed.canSend) {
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
    banning?.let { line ->
        AlertDialog(
            onDismissRequest = { banning = null },
            containerColor = Raised,
            title = { Text("Ban ${line.author}?", color = Bright) },
            text = { Text("They will not be able to write in your chat until you unban them on Twitch.") },
            confirmButton = {
                TextButton(onClick = {
                    model.moderate(Moderation.Ban, line)
                    banning = null
                }) { Text("Ban", color = Accent) }
            },
            dismissButton = { TextButton(onClick = { banning = null }) { Text("Cancel", color = Bright) } },
        )
    }
}

@Composable
private fun Lines(model: RemoteViewModel, inset: Dp, onReply: (ChatLine) -> Unit, onBan: (ChatLine) -> Unit) {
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
        items(lines.asReversed(), key = { it.id }) { line -> Line(model, line, inset, onReply, onBan) }
    }
}

@Composable
private fun Line(model: RemoteViewModel, line: ChatLine, inset: Dp, onReply: (ChatLine) -> Unit, onBan: (ChatLine) -> Unit) {
    val feed = model.feed
    var open by remember { mutableStateOf(false) }
    // Nobody moderates the channel's owner.
    val moderable = feed.canModerate && !line.broadcaster
    val delete = moderable && line.messageId != null
    val user = moderable && line.userId != null
    Box {
        Text(
            buildAnnotatedString {
                withStyle(SpanStyle(color = authorColor(line.color), fontWeight = FontWeight.SemiBold)) { append(line.author) }
                append("  ")
                append(line.text)
            },
            color = Bright,
            fontSize = 15.sp,
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = feed.canSend || delete || user, onClickLabel = "Message options") { open = true }
                .padding(horizontal = inset, vertical = 6.dp),
        )
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            @Composable
            fun Choice(text: String, onClick: () -> Unit) = DropdownMenuItem(
                text = { Text(text) },
                onClick = {
                    open = false
                    onClick()
                },
            )
            if (feed.canSend) Choice("Reply to ${line.author}") { onReply(line) }
            if (delete) Choice("Delete message") { model.moderate(Moderation.Delete, line) }
            if (user) {
                Choice("Time out for 10 minutes") { model.moderate(Moderation.Timeout, line) }
                Choice("Ban…") { onBan(line) }
                Choice("Shoutout") { model.moderate(Moderation.Shoutout, line) }
            }
        }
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
