package com.jvilledev.live

import android.graphics.BitmapFactory
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlinx.coroutines.delay
import kotlinx.coroutines.suspendCancellableCoroutine
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONException
import org.json.JSONObject

/** `null` is something the PC does not measure. */
data class Stats(
    val pcCpu: Double?,
    val pcGpu: Double?,
    val ramUsedMb: Double?,
    val ramTotalMb: Double?,
    val liveCpu: Double?,
    val liveRamMb: Double?,
    val renderFps: Double?,
    val droppedEncoder: Long?,
    val kbps: Double?,
    val fps: Double?,
    val droppedNetwork: Long?,
    val viewers: Long?,
)

data class ChatLine(val id: String, val author: String, val color: String?, val text: String)

sealed interface FeedMessage {
    data class Numbers(val stats: Stats) : FeedMessage
    data class Chat(val connected: Boolean, val lines: List<ChatLine>) : FeedMessage
    /** The peak of each channel in dBFS; a muted or silent one is left out. */
    data class Levels(val peaks: Map<String, Float>) : FeedMessage
}

fun parseFeed(json: String): FeedMessage? = try {
    val root = JSONObject(json)
    fun JSONObject?.number(key: String) = this?.takeUnless { it.isNull(key) }?.optDouble(key)?.takeUnless { it.isNaN() }
    when (root.optString("type")) {
        "stats" -> {
            val pc = root.optJSONObject("pc")
            val live = root.optJSONObject("live")
            val stream = root.optJSONObject("stream")
            FeedMessage.Numbers(
                Stats(
                    pcCpu = pc.number("cpu_pct"),
                    pcGpu = pc.number("gpu_pct"),
                    ramUsedMb = pc.number("ram_used_mb"),
                    ramTotalMb = pc.number("ram_total_mb"),
                    liveCpu = live.number("cpu_pct"),
                    liveRamMb = live.number("ram_mb"),
                    renderFps = live.number("render_fps"),
                    droppedEncoder = live.number("dropped_encoder")?.toLong(),
                    kbps = stream.number("kbps"),
                    fps = stream.number("fps"),
                    droppedNetwork = stream.number("dropped_network")?.toLong(),
                    viewers = stream.number("viewers")?.toLong(),
                ),
            )
        }
        "audio" -> {
            val channels = root.getJSONArray("channels")
            FeedMessage.Levels(
                (0 until channels.length()).map { channels.getJSONObject(it) }
                    .filterNot { it.isNull("peak_db") }
                    .associate { it.getString("channel") to it.getDouble("peak_db").toFloat() },
            )
        }
        "chat" -> {
            val messages = root.getJSONArray("messages")
            FeedMessage.Chat(
                root.getBoolean("connected"),
                (0 until messages.length()).map { index ->
                    val line = messages.getJSONObject(index)
                    ChatLine(
                        id = line.getString("id"),
                        author = line.getString("author"),
                        color = if (line.isNull("color")) null else line.getString("color"),
                        text = line.getString("text"),
                    )
                },
            )
        }
        else -> null
    }
} catch (_: JSONException) {
    null
}

private const val PREVIEW = """{"type":"preview","max_width":640,"fps":30,"edit":true}"""
private const val CHAT_KEPT = 100

/** What Live pushes while the screen is on: the picture, the numbers and the chat. */
class Feed {
    var frame by mutableStateOf<ImageBitmap?>(null)
        private set
    /** The scene being prepared in studio mode. */
    var nextFrame by mutableStateOf<ImageBitmap?>(null)
        private set

    fun dropNextFrame() {
        nextFrame = null
    }

    var stats by mutableStateOf<Stats?>(null)
        private set
    var levels by mutableStateOf(emptyMap<String, Float>())
        private set
    var chat by mutableStateOf(emptyList<ChatLine>())
        private set
    var chatConnected by mutableStateOf(false)
        private set

    /** Why nothing is arriving. */
    var problem by mutableStateOf<String?>(null)
        private set

    /** Listens to [connection] until cancelled, reconnecting when the link drops. */
    suspend fun run(connection: Connection) {
        val builder = OkHttpClient.Builder().pingInterval(10, TimeUnit.SECONDS)
        val pin = connection.pin
        if (pin != null) {
            val (sockets, trust) = pinnedTls(pin)
            builder.sslSocketFactory(sockets, trust).hostnameVerifier { _, _ -> true }
        }
        val client = builder.build()
        val request = Request.Builder()
            .url("${if (pin == null) "http" else "https"}://${connection.host}:${connection.port}/ws")
            .header("Authorization", "Bearer ${connection.token}")
            .build()
        try {
            while (true) {
                listen(client, request)
                // What is on screen is no longer true.
                frame = null
                nextFrame = null
                stats = null
                levels = emptyMap()
                chatConnected = false
                delay(3_000)
            }
        } finally {
            frame = null
            nextFrame = null
            stats = null
            levels = emptyMap()
            chat = emptyList()
            client.dispatcher.executorService.shutdown()
        }
    }

    private suspend fun listen(client: OkHttpClient, request: Request) = suspendCancellableCoroutine { done ->
        val socket = client.newWebSocket(
            request,
            object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    problem = null
                    chat = emptyList()
                    webSocket.send(PREVIEW)
                }

                override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                    if (!done.isActive) return
                    val data = bytes.toByteArray()
                    // A bare JPEG starts with 0xFF; otherwise a byte says which picture follows.
                    val tagged = data.isNotEmpty() && data[0] != 0xFF.toByte()
                    val offset = if (tagged) 1 else 0
                    val picture = BitmapFactory.decodeByteArray(data, offset, data.size - offset)?.asImageBitmap() ?: return
                    if (tagged && data[0] == 1.toByte()) nextFrame = picture else frame = picture
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    if (!done.isActive) return
                    when (val message = parseFeed(text)) {
                        is FeedMessage.Numbers -> stats = message.stats
                        is FeedMessage.Levels -> levels = message.peaks
                        is FeedMessage.Chat -> {
                            chatConnected = message.connected
                            chat = (chat + message.lines).distinctBy { it.id }.takeLast(CHAT_KEPT)
                        }
                        null -> {}
                    }
                }

                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                    webSocket.close(1000, null)
                    if (done.isActive) done.resume(Unit)
                }

                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    if (!done.isActive) return
                    problem = if (response?.code == 404) {
                        "Update Live on your PC to see this."
                    } else {
                        "The live feed is not available."
                    }
                    done.resume(Unit)
                }
            },
        )
        done.invokeOnCancellation { socket.cancel() }
    }
}
