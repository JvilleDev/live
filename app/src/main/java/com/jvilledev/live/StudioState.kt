package com.jvilledev.live

import org.json.JSONArray
import org.json.JSONObject

/** Something placed in a scene. */
data class Source(val id: String, val name: String, val kind: String, val visible: Boolean)

/** [active] is the scene on air; [sources] are listed front to back. */
data class Scene(val id: String, val name: String, val active: Boolean, val sources: List<Source> = emptyList())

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
    /** The scene being edited, or `null` from a Live without studio mode for remotes. */
    val editSceneId: String?,
    val error: String?,
) {
    val studioReady: Boolean get() = editSceneId != null

    /** The scene whose sources are being worked on: the previewed one in studio mode, else on air. */
    val workingScene: Scene?
        get() = scenes.firstOrNull { studioMode && it.id == editSceneId } ?: scenes.firstOrNull { it.active }

    val streaming: Boolean get() = streamState != "idle" && !streamState.startsWith("error")

    companion object {
        fun parse(json: String): StudioState {
            val root = JSONObject(json)
            val stream = root.getJSONObject("stream")
            return StudioState(
                scenes = root.getJSONArray("scenes").objects().map {
                    Scene(
                        id = it.getString("scene_id"),
                        name = it.getString("name"),
                        active = it.getBoolean("active"),
                        sources = it.optJSONArray("items_bottom_to_top")?.objects().orEmpty().asReversed().map { item ->
                            Source(
                                id = item.getString("item_id"),
                                name = item.text("name") ?: "Source",
                                kind = item.optJSONObject("source")?.optString("kind").orEmpty(),
                                visible = item.getBoolean("visible"),
                            )
                        },
                    )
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
                editSceneId = root.text("edit_scene_id"),
                error = root.text("engine_error") ?: root.text("record_error"),
            )
        }

        private fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }

        private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)

        private fun JSONObject.number(key: String) = if (isNull(key)) null else getLong(key)
    }
}
