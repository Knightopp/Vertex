package com.vertex.remote.core

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.UUID
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManager
import javax.net.ssl.X509TrustManager

/**
 * One-shot pinned TLS WebSocket client for Vertex Remote LAN communication.
 * Pins the exact SHA-256 fingerprint of the PC's self-signed TLS cert from the QR code.
 * Also verifies the PC's ECDSA P-256 signature on every ack/stats payload.
 */
object LanClient {
    private fun pinnedClient(expectedSha256Hex: String): OkHttpClient {
        val expected = expectedSha256Hex.trim().lowercase()
        val trustManager = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) = Unit
            override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
                val leaf = chain?.firstOrNull()
                    ?: throw CertificateException("Empty TLS certificate chain")
                val actual = Protocol.sha256Hex(leaf.encoded).lowercase()
                if (actual != expected) {
                    throw CertificateException("TLS certificate pin mismatch")
                }
            }
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }

        val sslContext = SSLContext.getInstance("TLS").apply {
            init(null, arrayOf<TrustManager>(trustManager), SecureRandom())
        }

        return OkHttpClient.Builder()
            .sslSocketFactory(sslContext.socketFactory, trustManager)
            .hostnameVerifier { _, _ -> true } // Verified strictly by SHA-256 certificate pin above
            .connectTimeout(4, TimeUnit.SECONDS)
            .readTimeout(6, TimeUnit.SECONDS)
            .build()
    }

    suspend fun pair(payload: PairingPayload, deviceId: String, deviceName: String): Pair<Boolean, String> =
        withContext(Dispatchers.IO) {
            val client = pinnedClient(payload.tlsCertSha256)
            val pubkey = KeystoreCrypto.devicePublicKeySpkiB64()
            val wire = JSONObject()
                .put("type", "pair")
                .put(
                    "request",
                    JSONObject()
                        .put("secret", payload.secret)
                        .put("device_id", deviceId)
                        .put("device_name", deviceName)
                        .put("device_pubkey_spki_b64", pubkey),
                )
                .toString()

            val reply = sendOneShot(client, "wss://${payload.lanAddr}", wire)
                ?: return@withContext false to "Connection timeout or TLS pin error"

            return@withContext try {
                val obj = JSONObject(reply)
                val resp = obj.getJSONObject("response")
                if (resp.getBoolean("ok")) true to "Paired with ${payload.pcName}"
                else false to resp.optString("error", "Pairing rejected")
            } catch (e: Exception) {
                false to "Bad pairing response: ${e.message}"
            }
        }

    suspend fun sendCommand(
        config: RemoteConfigStore,
        action: String,
        payloadJson: String = "{}",
    ): AckResult = withContext(Dispatchers.IO) {
        val addr = config.lanAddr ?: return@withContext AckResult("", false, false, "not_paired", "Not paired")
        val pin = config.tlsCertSha256 ?: return@withContext AckResult("", false, false, "not_paired", "Missing TLS pin")
        val pcPub = config.pcSigningPubkeySpkiB64
            ?: return@withContext AckResult("", false, false, "not_paired", "Missing PC signing key")

        val cmdId = UUID.randomUUID().toString()
        val now = System.currentTimeMillis()
        val expires = now + Protocol.DEFAULT_TTL_MS
        val signingBytes = Protocol.commandSigningBytes(cmdId, Protocol.VERSION, config.deviceId, now, expires, action, payloadJson)
        val sig = KeystoreCrypto.signDerB64(signingBytes)
        val wire = Protocol.buildCommandMessage(cmdId, config.deviceId, action, payloadJson, now, expires, sig)

        val raw = sendOneShot(pinnedClient(pin), "wss://$addr", wire)
            ?: return@withContext AckResult(cmdId, false, false, "offline_or_timeout", "PC unreachable on LAN")

        try {
            val env = JSONObject(raw).getJSONObject("envelope")
            val rCmdId = env.getString("cmd_id")
            val rVer = env.getInt("protocol_version")
            val rPcId = env.getString("pc_id")
            val rIssued = env.getLong("issued_at_ms")
            val rOk = env.getBoolean("ok")
            val rErrCode = if (env.isNull("error_code")) null else env.getString("error_code")
            val rErrMsg = if (env.isNull("error_message")) null else env.getString("error_message")
            val rData = env.optString("data_json", "")
            val rSig = env.getString("signature")

            val ackBytes = Protocol.ackSigningBytes(rCmdId, rVer, rPcId, rIssued, rOk, rErrCode, rData)
            val verified = KeystoreCrypto.verifyPcSignature(pcPub, ackBytes, rSig)
            if (!verified) {
                return@withContext AckResult(rCmdId, false, false, "bad_pc_signature", "PC signature check failed!")
            }

            AckResult(rCmdId, rOk, true, rErrCode, rErrMsg, rData)
        } catch (e: Exception) {
            AckResult(cmdId, false, false, "parse_error", e.message)
        }
    }

    private suspend fun sendOneShot(client: OkHttpClient, url: String, message: String): String? {
        val deferred = CompletableDeferred<String?>()
        val ws = client.newWebSocket(
            Request.Builder().url(url).build(),
            object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    webSocket.send(message)
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    deferred.complete(text)
                    webSocket.close(1000, "done")
                }

                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    deferred.complete(null)
                }
            },
        )
        return try {
            withTimeout(6_000L) { deferred.await() }
        } catch (_: Exception) {
            ws.cancel()
            null
        }
    }
}
