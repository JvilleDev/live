package com.jvilledev.live

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class FeedTest {
    @Test
    fun whatIsNotMeasuredStaysEmpty() {
        val message = parseFeed("""{"type":"stats","pc":{"cpu_pct":34,"gpu_pct":null},"stream":{"kbps":6000}}""")
        val stats = (message as FeedMessage.Numbers).stats
        assertEquals(34.0, stats.pcCpu!!, 0.0)
        assertNull(stats.pcGpu)
        assertNull(stats.viewers)
        assertEquals(6000.0, stats.kbps!!, 0.0)
    }

    @Test
    fun mutedOrSilentChannelsHaveNoLevel() {
        val message = parseFeed("""{"type":"audio","channels":[{"channel":"Mic","peak_db":-12.5},{"channel":"Game","peak_db":null}]}""")
        assertEquals(FeedMessage.Levels(mapOf("Mic" to -12.5f)), message)
    }

    @Test
    fun readsChat() {
        val message = parseFeed("""{"type":"chat","connected":true,"messages":[{"id":"1","author":"a","color":null,"text":"hi"}]}""")
        assertEquals(FeedMessage.Chat(true, listOf(ChatLine("1", "a", null, "hi"))), message)
        assertNull(parseFeed("nonsense"))
    }
}
