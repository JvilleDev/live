package com.jvilledev.live

import org.json.JSONArray
import org.json.JSONObject

data class Scene(val id: String, val name: String, val active: Boolean)

data class Channel(val name: String, val muted: Boolean, val gain: Float, val error: String?)

data class Destination(val name: String, val state: String)

/** What the desktop app's `get_state` tool reports, reduced to what the remote shows. */
data class StudioState(
    val scenes: List<Scene>,
    val channels: List<Channel>,
    val streamState: String,
    val uptimeSecs: Long?,
    val destinations: List<Destination>,
    val recordingSecs: Long?,
    val studioMode: Boolean,
    val error: String?,
) {
    val streaming: Boolean get() = streamState != "idle" && !streamState.startsWith("error")

    companion object {
        fun parse(json: String): StudioState {
            val root = JSONObject(json)
            val stream = root.getJSONObject("stream")
            return StudioState(
                scenes = root.getJSONArray("scenes").objects().map {
                    Scene(it.getString("scene_id"), it.getString("name"), it.getBoolean("active"))
                },
                channels = root.getJSONArray("audio").objects().map {
                    Channel(
                        name = it.getString("channel"),
                        muted = it.getBoolean("muted"),
                        gain = it.getDouble("gain").toFloat(),
                        error = it.text("error"),
                    )
                },
                streamState = stream.getString("state"),
                uptimeSecs = stream.number("uptime_secs"),
                destinations = stream.optJSONArray("destinations")?.objects().orEmpty().map {
                    Destination(it.getString("name"), it.getString("state"))
                },
                recordingSecs = root.optJSONObject("recording")?.number("secs"),
                studioMode = root.optBoolean("studio_mode"),
                error = root.text("engine_error") ?: root.text("record_error"),
            )
        }

        private fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }

        private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)

        private fun JSONObject.number(key: String) = if (isNull(key)) null else getLong(key)
    }
}
