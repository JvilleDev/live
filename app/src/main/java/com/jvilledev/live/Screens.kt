package com.jvilledev.live

import android.text.format.DateUtils
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp

@Composable
fun ConnectScreen(onConnect: (Int, String) -> Unit) {
    var port by rememberSaveable { mutableStateOf(TokenStore.DEFAULT_PORT.toString()) }
    // Not saveable: the token must not end up in the saved instance state.
    var token by remember { mutableStateOf("") }
    val number = port.toIntOrNull()?.takeIf { it in 1..65535 }

    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(24.dp), Arrangement.spacedBy(16.dp)) {
        Text("Connect to Live", style = MaterialTheme.typography.headlineMedium)
        Text("Plug the phone into the PC with USB, run `adb reverse tcp:47800 tcp:47800` and enter the token from Live's mcp.json.")
        OutlinedTextField(
            value = port,
            onValueChange = { port = it },
            label = { Text("Port") },
            singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = token,
            onValueChange = { token = it.trim() },
            label = { Text("Token") },
            singleLine = true,
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
            modifier = Modifier.fillMaxWidth(),
        )
        Button(
            onClick = { onConnect(number!!, token) },
            enabled = number != null && token.isNotEmpty(),
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Connect") }
    }
}

@Composable
fun RemoteScreen(model: RemoteViewModel) {
    val state = model.state
    var confirmStream by remember { mutableStateOf<Boolean?>(null) }

    LazyColumn(
        Modifier.fillMaxSize().safeDrawingPadding(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Live Remote", style = MaterialTheme.typography.headlineMedium, modifier = Modifier.weight(1f))
                TextButton(onClick = model::disconnect) { Text("Forget") }
            }
        }
        model.actionError?.let { error ->
            item {
                TextButton(onClick = model::dismissActionError) {
                    Text("$error (tap to dismiss)", color = MaterialTheme.colorScheme.error)
                }
            }
        }
        if (state == null) {
            item { Text(model.connectionError ?: "Connecting…") }
            return@LazyColumn
        }
        state.error?.let { item { Text(it, color = MaterialTheme.colorScheme.error) } }

        item {
            val time = state.uptimeSecs?.takeIf { state.streaming }?.let { " · " + DateUtils.formatElapsedTime(it) }.orEmpty()
            Text("Stream: ${state.streamState}$time")
        }
        items(state.destinations) { Text("${it.name}: ${it.state}", style = MaterialTheme.typography.bodySmall) }
        item {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = { confirmStream = !state.streaming }) {
                    Text(if (state.streaming) "Stop stream" else "Go live")
                }
                OutlinedButton(onClick = { model.setRecording(state.recordingSecs == null) }) {
                    Text(state.recordingSecs?.let { "Stop rec " + DateUtils.formatElapsedTime(it) } ?: "Record")
                }
            }
        }

        item { Text("Scenes", style = MaterialTheme.typography.titleLarge) }
        if (state.studioMode) {
            item { Text("Studio mode is on: choosing a scene sends it straight to the stream.") }
        }
        items(state.scenes, key = { it.id }) { scene ->
            if (scene.active) {
                Button(onClick = {}, modifier = Modifier.fillMaxWidth()) { Text(scene.name) }
            } else {
                OutlinedButton(onClick = { model.selectScene(scene.id) }, modifier = Modifier.fillMaxWidth()) { Text(scene.name) }
            }
        }

        item { Text("Audio", style = MaterialTheme.typography.titleLarge) }
        items(state.channels, key = { "audio:" + it.name }) { ChannelRow(it, model) }
    }

    confirmStream?.let { start ->
        AlertDialog(
            onDismissRequest = { confirmStream = null },
            title = { Text(if (start) "Go live?" else "Stop the stream?") },
            confirmButton = {
                TextButton(onClick = {
                    model.setStreaming(start)
                    confirmStream = null
                }) { Text(if (start) "Go live" else "Stop") }
            },
            dismissButton = { TextButton(onClick = { confirmStream = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun ChannelRow(channel: Channel, model: RemoteViewModel) {
    // While the finger is down the slider shows its own value, not the polled one.
    var dragged by remember { mutableStateOf<Float?>(null) }
    val gain = dragged ?: channel.gain

    Column {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("${channel.name} · ${(gain * 100).toInt()}%", Modifier.weight(1f))
            Switch(checked = !channel.muted, onCheckedChange = { model.setMuted(channel.name, !it) })
        }
        Slider(
            value = gain.coerceIn(0f, 4f),
            onValueChange = { dragged = it },
            onValueChangeFinished = {
                dragged?.let { model.setGain(channel.name, it) }
                dragged = null
            },
            valueRange = 0f..4f,
        )
        channel.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    }
}
