package com.vertex.remote

import com.vertex.remote.core.Protocol
import org.junit.Assert.assertEquals
import org.junit.Test

class ProtocolTest {
    @Test
    fun canonicalCommandBytesMatchRustFormat() {
        val bytes = Protocol.commandSigningBytes(
            cmdId = "cmd-1",
            protocolVersion = 1,
            deviceId = "phone-1",
            issuedAtMs = 1000L,
            expiresAtMs = 16000L,
            action = "lock",
            payloadJson = "{}",
        )
        val expectedHash = Protocol.sha256Hex("{}".toByteArray(Charsets.UTF_8))
        assertEquals(
            "v1|cmd|cmd-1|1|phone-1|1000|16000|lock|$expectedHash",
            String(bytes, Charsets.UTF_8),
        )
    }

    @Test
    fun canonicalAckBytesMatchRustFormat() {
        val bytes = Protocol.ackSigningBytes(
            cmdId = "cmd-1",
            protocolVersion = 1,
            pcId = "pc-1",
            issuedAtMs = 2000L,
            ok = true,
            errorCode = null,
            dataJson = """{"ok":true}""",
        )
        val expectedHash = Protocol.sha256Hex("""{"ok":true}""".toByteArray(Charsets.UTF_8))
        assertEquals(
            "v1|ack|cmd-1|1|pc-1|2000|true||$expectedHash",
            String(bytes, Charsets.UTF_8),
        )
    }
}
