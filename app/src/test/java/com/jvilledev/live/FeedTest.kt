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
    fun asksForAHeightOnlyWhenOneIsChosen() {
        assertEquals(false, previewRequest(null).contains("height"))
        assertEquals(true, previewRequest(720).endsWith(""","height":720}"""))
    }

    @Test
    fun readsWhatModeratingNeeds() {
        val message = parseFeed(
            """{"type":"chat","connected":true,"can_send":true,"can_moderate":true,"deleted":["1"],""" +
                """"messages":[{"id":"2","author":"a","color":null,"text":"hi","user_id":"42","message_id":null,"broadcaster":false}]}""",
        )
        assertEquals(FeedMessage.Chat(true, listOf(ChatLine("2", "a", null, "hi", userId = "42")), true, true, setOf("1")), message)
    }

    @Test
    fun readsHowARequestEnded() {
        assertEquals(FeedMessage.Result(false, true, null), parseFeed("""{"type":"chat_sent","ok":true}"""))
        assertEquals(FeedMessage.Result(true, false, "no"), parseFeed("""{"type":"moderation","ok":false,"text":"no"}"""))
    }

    @Test
    fun writesWhatThePcReads() {
        assertEquals("say \"hi\"", org.json.JSONObject(chatRequest("say \"hi\"")).getString("text"))
        val timeout = org.json.JSONObject(moderationRequest(Moderation("timeout", userId = "42", seconds = 600)))
        assertEquals("timeout", timeout.getString("action"))
        assertEquals("42", timeout.getString("user_id"))
        assertEquals(600, timeout.getInt("seconds"))
        assertEquals(false, timeout.has("message_id"))
    }

    @Test
    fun readsHowTheChatIsRestricted() {
        val message = parseFeed(
            """{"type":"channel","modes":{"slow":true,"followers":false,"subscribers":false,"emotes":true,"unique":false},""" +
                """"shield":null,"banned":[{"user_id":"7","name":"b","timed_out":true}]}""",
        )
        assertEquals(FeedMessage.Channel(setOf(ChatMode.Slow, ChatMode.Emotes), null, listOf(Banned("7", "b", true))), message)
        assertEquals(FeedMessage.Channel(null, false, null), parseFeed("""{"type":"channel","modes":null,"shield":false,"banned":null}"""))
    }

    @Test
    fun readsChat() {
        val message = parseFeed("""{"type":"chat","connected":true,"messages":[{"id":"1","author":"a","color":null,"text":"hi"}]}""")
        assertEquals(FeedMessage.Chat(true, listOf(ChatLine("1", "a", null, "hi"))), message)
        assertNull(parseFeed("nonsense"))
    }

    @Test
    fun `viewers say where they are once TikTok tells`() {
        val stats = Stats(null, null, null, null, null, null, null, null, null, null, null, viewers = 12)
        assertEquals("12 viewers", stats.viewersText())
        assertEquals("Twitch 9 \u00b7 TikTok 3", stats.copy(twitchViewers = 9, tiktokViewers = 3).viewersText())
        assertEquals("TikTok 3", stats.copy(tiktokViewers = 3).viewersText())
    }
}
