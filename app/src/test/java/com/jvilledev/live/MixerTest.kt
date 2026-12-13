package com.jvilledev.live

import org.junit.Assert.assertEquals
import org.junit.Test

class MixerTest {
    @Test
    fun faderScaleMatchesTheDesktop() {
        assertEquals(0f, gainToDb(1f), 0.001f)
        assertEquals(-12f, gainToDb(0.25118864f), 0.001f)
        assertEquals(FLOOR_DB, gainToDb(0f), 0f)
        assertEquals(0f, dbToGain(FLOOR_DB), 0f)
        assertEquals(1f, dbToGain(0f), 0.0001f)
    }
}
