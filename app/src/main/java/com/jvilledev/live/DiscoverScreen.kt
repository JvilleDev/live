package com.jvilledev.live

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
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

    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 28.dp, vertical = 24.dp)) {
        if (pairing == null) {
            Title("Choose your PC")
            Text("Phone and PC on the same network, with network access turned on in Live.")
            LazyColumn(
                Modifier.weight(1f).padding(top = 32.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                items(model.found, key = { it.host }) { pc ->
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(28.dp))
                            .background(Raised)
                            .clickable(role = Role.Button) { model.pair(pc) }
                            .padding(24.dp),
                    ) {
                        Text(pc.name, color = Bright, fontSize = 20.sp, fontWeight = FontWeight.Medium)
                        Text(pc.host, color = Muted, fontSize = 14.sp, fontFamily = Mono)
                    }
                }
                item { Text("Searching…", color = Muted) }
            }
            model.pairingError?.let { Text(it, color = Warning, modifier = Modifier.padding(bottom = 8.dp)) }
            TextButton(onClick = onUsb, modifier = Modifier.align(Alignment.CenterHorizontally)) {
                Text("Use a USB cable instead", color = Muted)
            }
        } else {
            Column(
                Modifier.weight(1f).fillMaxWidth(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                val code = pairing.code
                if (code == null) {
                    CircularProgressIndicator()
                    Text("Asking ${pairing.pc.name}…", modifier = Modifier.padding(top = 32.dp))
                } else {
                    Title("Accept on your PC")
                    Text("Check that ${pairing.pc.name} shows this code.", textAlign = TextAlign.Center)
                    Text(
                        code.chunked(3).joinToString(" "),
                        color = Bright,
                        fontSize = 52.sp,
                        fontFamily = Mono,
                        maxLines = 1,
                        modifier = Modifier.padding(top = 40.dp),
                    )
                }
            }
            TextButton(onClick = model::cancelPairing, modifier = Modifier.align(Alignment.CenterHorizontally)) {
                Text("Cancel", color = Bright)
            }
        }
    }
}

@Composable
private fun Title(text: String) {
    Text(
        text,
        color = Bright,
        fontSize = 34.sp,
        lineHeight = 40.sp,
        fontWeight = FontWeight.Medium,
        modifier = Modifier.padding(top = 24.dp, bottom = 16.dp),
    )
}
