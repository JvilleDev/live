package com.jvilledev.live

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

class RemoteViewModel(application: Application) : AndroidViewModel(application) {
    private val store = TokenStore(application)
    private var client by mutableStateOf(store.load()?.let { (port, token) -> StudioClient(port, token) })

    val configured: Boolean get() = client != null

    /** `null` until the desktop app has answered. */
    var state by mutableStateOf<StudioState?>(null)
        private set

    /** Why the desktop app can't be reached. */
    var connectionError by mutableStateOf<String?>(null)
        private set

    /** Why the last action was refused. */
    var actionError by mutableStateOf<String?>(null)
        private set

    fun connect(port: Int, token: String) {
        store.save(port, token)
        state = null
        connectionError = null
        client = StudioClient(port, token)
    }

    fun disconnect() {
        store.clear()
        client = null
        state = null
        connectionError = null
        actionError = null
    }

    /** Runs while the screen is visible. */
    suspend fun poll() {
        while (true) {
            refresh()
            delay(1_000)
        }
    }

    private suspend fun refresh() {
        val current = client ?: return
        try {
            val next = current.state()
            if (client !== current) return
            state = next
            connectionError = null
        } catch (e: StudioException) {
            if (client !== current) return
            state = null
            connectionError = e.message
        }
    }

    fun selectScene(id: String) = run("set_active_scene", JSONObject().put("scene_id", id))

    fun setMuted(channel: String, muted: Boolean) =
        run("set_audio", JSONObject().put("channel", channel).put("muted", muted))

    fun setGain(channel: String, gain: Float) =
        run("set_audio", JSONObject().put("channel", channel).put("gain", gain.toDouble()))

    fun setStreaming(on: Boolean) = run(if (on) "start_stream" else "stop_stream")

    fun setRecording(on: Boolean) = run(if (on) "start_recording" else "stop_recording")

    fun dismissActionError() {
        actionError = null
    }

    private fun run(tool: String, arguments: JSONObject = JSONObject()) {
        val current = client ?: return
        viewModelScope.launch {
            try {
                current.call(tool, arguments)
                actionError = null
                refresh()
            } catch (e: CancellationException) {
                throw e
            } catch (e: StudioException) {
                actionError = e.message
            }
        }
    }
}
