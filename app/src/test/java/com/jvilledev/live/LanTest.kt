package com.jvilledev.live

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test

class LanTest {
    @Test
    fun readsOnlyRepliesFromLive() {
        assertEquals(Pc("Desk", "192.168.1.5", 47802), parseReply("""{"live":1,"name":"Desk","port":47802}""", "192.168.1.5"))
        assertNull(parseReply("""{"live":1,"name":"Desk","port":0}""", "192.168.1.5"))
        assertNull(parseReply("hello", "192.168.1.5"))
    }

    @Test
    fun codeMatchesTheDesktopExample() {
        val code = verificationCode(sha256("cert".toByteArray()), ByteArray(16) { it.toByte() }, ByteArray(16) { (it + 16).toByte() })
        assertEquals("235962", code)
    }

    @Test
    fun codeDependsOnTheCertificate() {
        val nonce = ByteArray(16) { it.toByte() }
        val code = verificationCode(ByteArray(32), nonce, nonce)
        assertEquals(6, code.length)
        assertNotEquals(code, verificationCode(ByteArray(32) { 1 }, nonce, nonce))
        assertEquals("0001ff", byteArrayOf(0, 1, -1).hex())
        assertEquals(listOf<Byte>(0, 1, -1), "0001ff".unhex().toList())
    }
}
