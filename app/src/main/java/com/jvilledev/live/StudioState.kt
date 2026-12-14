package com.jvilledev.live

import org.json.JSONArray
import org.json.JSONObject

/** Something placed in a scene. */
data class Source(val id: String, val name: String, val kind: String, val visible: Boolean)

/** [active] is the scene on air; [sources] are listed front to back. */
data class Scene(
    val id: String,
    val name: String,
    val active: Boolean,
    val sources: List<Source> = emptyList(),
    val groupId: String? = null,
)

/** A named set of scenes in the list; [collapsed] is how the PC has it. */
data class SceneGroup(val id: String, val name: String, val collapsed: Boolean)

/** One line of the scene list at its top level. */
sealed interface Listed {
    data class Loose(val scene: Scene) : Listed
    data class Grouped(val group: SceneGroup, val scenes: List<Scene>) : Listed
}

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
    /** Every group of the scene list, the empty ones too. */
    val groups: List<SceneGroup> = emptyList(),
) {
    /** The scene list as the PC shows it: each group where its first scene is, the empty ones last. */
    fun listed(): List<Listed> {
        val byId = groups.associateBy { it.id }
        val members = scenes.groupBy { it.groupId }
        val used = mutableSetOf<String>()
        val lines = scenes.mapNotNull { scene ->
            val group = byId[scene.groupId]
            when {
                group == null -> Listed.Loose(scene)
                used.add(group.id) -> Listed.Grouped(group, members.getValue(group.id))
                else -> null
            }
        }
        return lines + groups.filter { it.id !in used }.map { Listed.Grouped(it, emptyList()) }
    }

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
                        groupId = it.text("group_id"),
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
                // Absent from a Live without scene groups.
                groups = root.optJSONArray("scene_groups")?.objects().orEmpty().map {
                    SceneGroup(it.getString("group_id"), it.getString("name"), it.optBoolean("collapsed"))
                },
            )
        }

        private fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }

        private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)

        private fun JSONObject.number(key: String) = if (isNull(key)) null else getLong(key)
    }
}
