package com.jvilledev.live

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StudioStateTest {
    @Test
    fun parsesWhatTheDesktopSends() {
        val state = StudioState.parse(
            """
            {
              "scenes": [{"scene_id": "a", "name": "Game", "active": true}],
              "studio_mode": false,
              "stream": {"state": "live", "uptime_secs": 65, "destinations": [{"name": "Twitch", "state": "live"}]},
              "audio": [{"channel": "Mic", "muted": false, "gain": 1.0, "error": null}],
              "recording": null,
              "record_error": null,
              "engine_error": null
            }
            """,
        )
        assertTrue(state.streaming)
        assertEquals("Game", state.scenes.single().name)
        assertEquals(65L, state.uptimeSecs)
        assertNull(state.recordingSecs)
        assertNull(state.channels.single().error)
        // A Live without scene groups sends neither the list nor the ids.
        assertTrue(state.groups.isEmpty())
        assertNull(state.scenes.single().groupId)
    }

    @Test
    fun listsScenesByGroupAsTheDesktopDoes() {
        val state = StudioState.parse(
            """
            {
              "scenes": [
                {"scene_id": "a", "name": "Intro", "active": false, "group_id": null},
                {"scene_id": "b", "name": "Game", "active": true, "group_id": "g"},
                {"scene_id": "c", "name": "Outro", "active": false, "group_id": null},
                {"scene_id": "d", "name": "Map", "active": false, "group_id": "g"}
              ],
              "scene_groups": [
                {"group_id": "empty", "name": "Later", "collapsed": false},
                {"group_id": "g", "name": "Match", "collapsed": true}
              ],
              "stream": {"state": "idle"},
              "audio": []
            }
            """,
        )
        val lines = state.listed().map {
            when (it) {
                is Listed.Loose -> it.scene.name
                is Listed.Grouped -> "${it.group.name}: ${it.scenes.joinToString { scene -> scene.name }}"
            }
        }
        assertEquals(listOf("Intro", "Match: Game, Map", "Outro", "Later: "), lines)
        assertTrue(state.groups.single { it.id == "g" }.collapsed)
    }
}
