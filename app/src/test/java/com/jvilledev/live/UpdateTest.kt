package com.jvilledev.live

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdateTest {
    private val sha = "a".repeat(64)

    private fun release(tag: String = "v0.5.0", name: String = "live-remote-android.apk", digest: String = "\"sha256:$sha\"") =
        """{"tag_name":"$tag","assets":[{"name":"live-setup-windows-x64.exe","size":9},
            {"name":"$name","size":1234,"digest":$digest}]}"""

    @Test
    fun comparesVersionsByNumber() {
        assertTrue(isNewer("0.4.1", "0.4.0"))
        assertTrue(isNewer("0.10.0", "0.9.9"))
        assertTrue(isNewer("1.0.0", "0.99.99"))
        assertFalse(isNewer("0.4.0", "0.4.0"))
        assertFalse(isNewer("0.3.9", "0.4.0"))
        assertFalse(isNewer("0.5", "0.4.0"))
        assertFalse(isNewer("0.5.0-rc1", "0.4.0"))
        assertFalse(isNewer("99999999999.0.0", "0.4.0"))
    }

    @Test
    fun readsANewerRelease() {
        val update = parseRelease(release(), "0.4.0")
        assertEquals(Update("0.5.0", 1234, sha), update)
        assertEquals(
            "https://github.com/JvilleDev/live/releases/download/v0.5.0/live-remote-android.apk",
            update?.url,
        )
    }

    @Test
    fun aDigestIsOptional() {
        assertEquals(Update("0.5.0", 1234, null), parseRelease(release(digest = "null"), "0.4.0"))
    }

    @Test
    fun offersNothingItCannotUse() {
        assertNull(parseRelease(release(tag = "v0.4.0"), "0.4.0"))
        assertNull(parseRelease(release(tag = "0.5.0"), "0.4.0"))
        assertNull(parseRelease(release(name = "other.apk"), "0.4.0"))
        assertNull(parseRelease(release(digest = "\"md5:abc\""), "0.4.0"))
        assertNull(parseRelease("""{"message":"Not Found"}""", "0.4.0"))
        assertNull(parseRelease("<html>", "0.4.0"))
    }
}
