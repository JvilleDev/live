package com.jvilledev.live

import android.app.Application
import android.content.Context
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

/** A request to join [pc]; the code appears once the PC has answered. */
data class Pairing(val pc: Pc, val code: String?)

class RemoteViewModel(application: Application) : AndroidViewModel(application) {
    private val store = TokenStore(application)
    private var client by mutableStateOf(store.load()?.let(::StudioClient))
    private var pairingJob: Job? = null

    /** The PCs that answered the last searches. */
    var found by mutableStateOf(emptyList<Pc>())
        private set

    /** The request waiting for an answer on a PC. */
    var pairing by mutableStateOf<Pairing?>(null)
        private set

    var pairingError by mutableStateOf<String?>(null)
        private set

    val configured: Boolean get() = client != null
    val connection: Connection? get() = client?.connection

    private val preferences = application.getSharedPreferences("preview", Context.MODE_PRIVATE)

    /** Preview, stats and chat, pushed by the desktop. */
    val feed = Feed(preferences.getInt("height", 0).takeIf { it > 0 })

    init {
        feed.onResult = ::onChatResult
    }

    /** What is being written in the chat; here so that turning the phone keeps it. */
    var draft by mutableStateOf("")
    private var lastSaid = ""
    /** The platform chosen to write in. */
    var chatTo by mutableStateOf<String?>(null)

    /** Something that went well and is worth saying. */
    var notice by mutableStateOf<String?>(null)
        private set

    fun dismissNotice() {
        notice = null
    }

    fun sendChat() {
        val text = draft.trim()
        if (text.isEmpty()) return
        val to = chatTarget(feed.targets, chatTo) ?: return
        if (feed.say(text, to)) {
            lastSaid = text
            draft = ""
        } else {
            actionError = "Not connected to Live."
        }
    }

    fun moderate(request: Moderation) {
        if (!feed.moderate(request)) actionError = "Not connected to Live."
    }

    private fun onChatResult(result: FeedMessage.Result) {
        if (result.ok) {
            if (result.moderation) notice = result.text
            return
        }
        actionError = result.text ?: "Twitch refused it."
        // Given back, so it need not be typed again.
        if (!result.moderation && draft.isEmpty()) draft = lastSaid
    }

    fun setPreviewHeight(height: Int?) {
        preferences.edit().putInt("height", height ?: 0).apply()
        feed.choose(height)
    }

    /** `null` until the desktop app has answered. */
    var state by mutableStateOf<StudioState?>(null)
        private set

    /** Why the desktop app can't be reached. */
    var connectionError by mutableStateOf<String?>(null)
        private set

    /** Why the last action was refused. */
    var actionError by mutableStateOf<String?>(null)
        private set

    suspend fun search() {
        found = discover()
    }

    fun pair(pc: Pc) {
        pairingError = null
        pairing = Pairing(pc, null)
        pairingJob = viewModelScope.launch {
            try {
                val request = PairingRequest.start(pc, Build.MODEL)
                pairing = Pairing(pc, request.code)
                connect(request.accept())
            } catch (e: StudioException) {
                pairingError = e.message
            }
            pairing = null
        }
    }

    fun cancelPairing() {
        pairingJob?.cancel()
        pairing = null
    }

    fun connect(connection: Connection) {
        store.save(connection)
        state = null
        connectionError = null
        client = StudioClient(connection)
    }

    /** The PC may have got another address: its certificate says which one it is. */
    private suspend fun relocate(lost: StudioClient) {
        val old = lost.connection
        if (old.pin == null) return
        for (pc in discover()) {
            if (pc.host == old.host && pc.port == old.port) continue
            val moved = old.copy(host = pc.host, port = pc.port)
            val answers = try {
                StudioClient(moved).state()
                true
            } catch (_: StudioException) {
                false
            }
            if (answers && client === lost) return connect(moved)
        }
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
            if (!next.studioMode) feed.dropNextFrame()
        } catch (e: StudioException) {
            if (client !== current) return
            state = null
            connectionError = e.message
            relocate(current)
        }
    }

    /** Groups folded or unfolded here; the rest are as the PC has them. */
    private var folds by mutableStateOf(mapOf<String, Boolean>())

    fun isFolded(group: SceneGroup) = folds[group.id] ?: group.collapsed

    fun toggleGroup(group: SceneGroup) {
        folds = folds + (group.id to !isFolded(group))
    }

    fun selectScene(id: String) = run("set_active_scene", JSONObject().put("scene_id", id))

    fun setMuted(channel: String, muted: Boolean) =
        run("set_audio", JSONObject().put("channel", channel).put("muted", muted))

    private val wantedGain = mutableMapOf<String, Float>()
    private val sendingGain = mutableSetOf<String>()

    /** A moving fader asks many times: one request at a time, always with the latest value. */
    fun setGain(channel: String, gain: Float) {
        val current = client ?: return
        wantedGain[channel] = gain
        if (!sendingGain.add(channel)) return
        viewModelScope.launch {
            try {
                while (true) {
                    val next = wantedGain.remove(channel) ?: break
                    current.call("set_audio", JSONObject().put("channel", channel).put("gain", next.toDouble()))
                }
                actionError = null
                refresh()
            } catch (e: StudioException) {
                wantedGain.remove(channel)
                actionError = e.message
            } finally {
                sendingGain.remove(channel)
            }
        }
    }

    fun setVisible(item: String, visible: Boolean) =
        run("update_item", JSONObject().put("item_id", item).put("visible", visible))

    fun setStudioMode(on: Boolean) = run("set_studio_mode", JSONObject().put("enabled", on))

    fun previewScene(id: String) = run("select_preview_scene", JSONObject().put("scene_id", id))

    fun transition() = run("studio_transition")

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
