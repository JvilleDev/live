package com.jvilledev.live

import android.os.Bundle
import android.graphics.Color
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT), SystemBarStyle.dark(Color.TRANSPARENT))
        setContent {
            LiveTheme {
                Surface(Modifier.fillMaxSize()) {
                    val model: RemoteViewModel = viewModel()
                    val lifecycle = LocalLifecycleOwner.current.lifecycle
                    LaunchedEffect(lifecycle) {
                        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { model.poll() }
                    }
                    val connection = model.connection
                    LaunchedEffect(lifecycle, connection) {
                        if (connection == null) return@LaunchedEffect
                        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { model.feed.run(connection) }
                    }
                    var usb by rememberSaveable { mutableStateOf(false) }
                    BackHandler(enabled = !model.configured && usb) { usb = false }
                    when {
                        model.configured -> RemoteScreen(model)
                        usb -> ConnectScreen { port, token -> model.connect(Connection.usb(port, token)) }
                        else -> DiscoverScreen(model) { usb = true }
                    }
                    UpdateDialog(viewModel())
                }
            }
        }
    }
}
