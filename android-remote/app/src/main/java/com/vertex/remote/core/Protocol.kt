package com.vertex.remote.core

import org.json.JSONObject
import java.security.MessageDigest

object Protocol {
    const val VERSION = 1
    const val DEFAULT_TTL_MS = 15_000L

    fun sha256Hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return digest.joinToString("") { "%02x".format(it) }
    }

    /** Exact canonical signing bytes matching `vertex-remote/src/protocol.rs`. */
    fun commandSigningBytes(
        cmdId: String,
        protocolVersion: Int,
        deviceId: String,
        issuedAtMs: Long,
        expiresAtMs: Long,
        action: String,
        payloadJson: String,
    ): ByteArray {
        val payloadHash = sha256Hex(payloadJson.toByteArray(Charsets.UTF_8))
        return "v1|cmd|$cmdId|$protocolVersion|$deviceId|$issuedAtMs|$expiresAtMs|$action|$payloadHash"
            .toByteArray(Charsets.UTF_8)
    }

    /** Exact canonical signing bytes matching `vertex-remote/src/protocol.rs`. */
    fun ackSigningBytes(
        cmdId: String,
        protocolVersion: Int,
        pcId: String,
        issuedAtMs: Long,
        ok: Boolean,
        errorCode: String?,
        dataJson: String,
    ): ByteArray {
        val dataHash = sha256Hex(dataJson.toByteArray(Charsets.UTF_8))
        return "v1|ack|$cmdId|$protocolVersion|$pcId|$issuedAtMs|$ok|${errorCode ?: ""}|$dataHash"
            .toByteArray(Charsets.UTF_8)
    }

    fun buildCommandMessage(
        cmdId: String,
        deviceId: String,
        action: String,
        payloadJson: String,
        issuedAtMs: Long,
        expiresAtMs: Long,
        signatureB64: String,
    ): String {
        val env = JSONObject()
            .put("cmd_id", cmdId)
            .put("protocol_version", VERSION)
            .put("device_id", deviceId)
            .put("issued_at_ms", issuedAtMs)
            .put("expires_at_ms", expiresAtMs)
            .put("action", action)
            .put("payload_json", payloadJson)
            .put("signature", signatureB64)
        return JSONObject()
            .put("type", "command")
            .put("envelope", env)
            .toString()
    }
}

data class PairingPayload(
    val protocolVersion: Int,
    val pcId: String,
    val pcName: String,
    val lanAddr: String,
    val tlsCertSha256: String,
    val pcSigningPubkeySpkiB64: String,
    val secret: String,
    val expiresAtMs: Long,
) {
    companion object {
        fun fromJson(raw: String): PairingPayload {
            val o = JSONObject(raw.trim())
            return PairingPayload(
                protocolVersion = o.getInt("protocol_version"),
                pcId = o.getString("pc_id"),
                pcName = o.getString("pc_name"),
                lanAddr = o.getString("lan_addr"),
                tlsCertSha256 = o.getString("tls_cert_sha256"),
                pcSigningPubkeySpkiB64 = o.getString("pc_signing_pubkey_spki_b64"),
                secret = o.getString("secret"),
                expiresAtMs = o.getLong("expires_at_ms"),
            )
        }
    }
}

data class AckResult(
    val cmdId: String,
    val ok: Boolean,
    val verifiedPcSignature: Boolean,
    val errorCode: String? = null,
    val errorMessage: String? = null,
    val dataJson: String = "",
)
