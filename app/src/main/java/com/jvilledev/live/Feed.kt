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
    /** The same, apart; a PC older than this sends neither. */
    val twitchViewers: Long? = null,
    val tiktokViewers: Long? = null,
)

/** Who is watching, saying where once there is more than Twitch; `null` when the PC does not know. */
fun Stats.viewersText(): String? = when (tiktokViewers) {
    null -> viewers?.let { "$it viewers" }
    else -> listOfNotNull(twitchViewers?.let { "Twitch $it" }, "TikTok $tiktokViewers").joinToString(" \u00b7 ")
}

/** [userId] and [messageId] are Twitch's, what moderating asks for; `null` where there is none. */
data class ChatLine(
    val id: String,
    val author: String,
    val color: String?,
    val text: String,
    val userId: String? = null,
    val messageId: String? = null,
    val broadcaster: Boolean = false,
    val moderator: Boolean = false,
    val vip: Boolean = false,
    /** Where it was written; `null` for Twitch's own chat. */
    val platform: String? = null,
)

/** A chat the PC can write in; [blocked] says why it cannot now. */
data class ChatTarget(val platform: String, val blocked: String? = null)

/** The chosen platform while it can be written to, else the first that can. */
fun chatTarget(targets: List<ChatTarget>, chosen: String?): String? {
    val ready = targets.filter { it.blocked == null }
    return (ready.firstOrNull { it.platform == chosen } ?: ready.firstOrNull())?.platform
}

/** What is typed, turned into an answer to [user]. */
fun answering(user: String, draft: String) = "@$user " + draft.replace(Regex("^@\\S+\\s*"), "")

/** What restricts the whole chat, by the name the PC knows it by. */
enum class ChatMode(val wire: String, val title: String) {
    Slow("slow", "Slow mode (30 s)"),
    Followers("followers", "Followers only (10 min)"),
    Subscribers("subscribers", "Subscribers only"),
    Emotes("emotes", "Emotes only"),
    Unique("unique", "Unique messages only"),
}

/** Someone who cannot write: banned, or timed out. */
data class Banned(val userId: String, val name: String, val timedOut: Boolean)

sealed interface FeedMessage {
    data class Numbers(val stats: Stats) : FeedMessage
    data class Chat(
        val connected: Boolean,
        val lines: List<ChatLine>,
        val canSend: Boolean = false,
        val canModerate: Boolean = false,
        val deleted: Set<String> = emptySet(),
        /** `null` with a Live from before there was a choice: it only writes in Twitch. */
        val targets: List<ChatTarget>? = null,
    ) : FeedMessage
    /** How the chat is restricted and who cannot write; `null` where Twitch has not answered. */
    data class Channel(val modes: Set<ChatMode>?, val shield: Boolean?, val banned: List<Banned>?) : FeedMessage
    /** How a message written here, or a moderation asked from here, ended. */
    data class Result(val moderation: Boolean, val ok: Boolean, val text: String?) : FeedMessage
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
                    twitchViewers = stream.number("twitch_viewers")?.toLong(),
                    tiktokViewers = stream.number("tiktok_viewers")?.toLong(),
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
            val deleted = root.optJSONArray("deleted")
            fun JSONObject.id(key: String) = if (isNull(key)) null else optString(key).ifEmpty { null }
            FeedMessage.Chat(
                root.getBoolean("connected"),
                (0 until messages.length()).map { index ->
                    val line = messages.getJSONObject(index)
                    ChatLine(
                        id = line.getString("id"),
                        author = line.getString("author"),
                        color = if (line.isNull("color")) null else line.getString("color"),
                        text = line.getString("text"),
                        userId = line.id("user_id"),
                        messageId = line.id("message_id"),
                        broadcaster = line.optBoolean("broadcaster"),
                        moderator = line.optBoolean("moderator"),
                        vip = line.optBoolean("vip"),
                        platform = line.id("platform"),
                    )
                },
                canSend = root.optBoolean("can_send"),
                canModerate = root.optBoolean("can_moderate"),
                deleted = deleted?.let { ids -> (0 until ids.length()).map(ids::getString).toSet() }.orEmpty(),
                targets = root.optJSONArray("targets")?.let { list ->
                    (0 until list.length()).map { list.getJSONObject(it) }.map { ChatTarget(it.getString("platform"), it.id("blocked")) }
                },
            )
        }
        "channel" -> {
            val modes = root.optJSONObject("modes")
            val banned = root.optJSONArray("banned")
            FeedMessage.Channel(
                modes = modes?.let { on -> ChatMode.entries.filter { on.optBoolean(it.wire) }.toSet() },
                shield = if (root.isNull("shield")) null else root.getBoolean("shield"),
                banned = banned?.let { list ->
                    (0 until list.length()).map { list.getJSONObject(it) }
                        .map { Banned(it.getString("user_id"), it.getString("name"), it.getBoolean("timed_out")) }
                },
            )
        }
        "chat_sent", "moderation" -> FeedMessage.Result(
            moderation = root.getString("type") == "moderation",
            ok = root.getBoolean("ok"),
            text = root.optString("text").ifEmpty { null },
        )
        else -> null
    }
} catch (_: JSONException) {
    null
}

/** The heights the picture can be asked in; `null` is as tall as the PC's own preview. */
val PreviewHeights = listOf(null, 360, 720, 1080)

internal fun previewRequest(height: Int?) =
    """{"type":"preview","max_width":640,"fps":30,"edit":true""" + (height?.let { ""","height":$it""" } ?: "") + "}"
private const val CHAT_KEPT = 100

/** The longest message Twitch takes. */
const val CHAT_MAX = 500

internal fun chatRequest(text: String, platform: String = "Twitch") =
    JSONObject().put("type", "chat_send").put("text", text).put("platform", platform).toString()

/** One thing asked of Twitch; [action] is what the PC calls it. */
data class Moderation(
    val action: String,
    val userId: String? = null,
    val messageId: String? = null,
    val seconds: Int? = null,
    val reason: String? = null,
    val on: Boolean? = null,
)

internal fun moderationRequest(request: Moderation) = JSONObject()
    .put("type", "moderate")
    .put("action", request.action)
    .putOpt("user_id", request.userId)
    .putOpt("message_id", request.messageId)
    .putOpt("seconds", request.seconds)
    .putOpt("reason", request.reason)
    .putOpt("on", request.on)
    .toString()

/** What Live pushes while the screen is on: the picture, the numbers and the chat. */
class Feed(height: Int? = null) {
    /** The resolution asked for the pictures. */
    var height by mutableStateOf(height)
        private set

    @Volatile
    private var socket: WebSocket? = null

    /** Ask for another resolution, on the connection there is. */
    fun choose(height: Int?) {
        this.height = height
        socket?.send(previewRequest(height))
    }

    /** Whether the PC's Twitch account may write in this chat, and moderate it. */
    var canSend by mutableStateOf(false)
        private set
    var canModerate by mutableStateOf(false)
        private set
    var targets by mutableStateOf(emptyList<ChatTarget>())
        private set

    /** `null` until the PC says, and with a Live too old to. */
    var channel by mutableStateOf<FeedMessage.Channel?>(null)
        private set

    var onResult: (FeedMessage.Result) -> Unit = {}

    /** Writes in the chat; `false` when there is no connection to send it on. */
    fun say(text: String, platform: String) = socket?.send(chatRequest(text, platform)) == true

    fun moderate(request: Moderation) = socket?.send(moderationRequest(request)) == true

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
                canSend = false
                targets = emptyList()
                canModerate = false
                channel = null
                delay(3_000)
            }
        } finally {
            frame = null
            nextFrame = null
            stats = null
            levels = emptyMap()
            chat = emptyList()
            chatConnected = false
            canSend = false
            targets = emptyList()
            canModerate = false
            channel = null
            socket = null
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
                    webSocket.send(previewRequest(height))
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
                            canSend = message.canSend
                            targets = message.targets ?: listOfNotNull(ChatTarget("Twitch").takeIf { message.canSend })
                            canModerate = message.canModerate
                            if (!message.canModerate) channel = null
                            chat = (chat + message.lines).distinctBy { it.id }
                                .filterNot { it.id in message.deleted }
                                .takeLast(CHAT_KEPT)
                        }
                        is FeedMessage.Channel -> channel = message
                        is FeedMessage.Result -> onResult(message)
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
        this.socket = socket
        done.invokeOnCancellation { socket.cancel() }
    }
}
