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
    }
}
