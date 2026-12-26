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
import java.util.UUID
import java.util.concurrent.TimeUnit

/**
 * Supabase Realtime Broadcast fallback client (untrusted transport).
 * Always signs commands with Android Keystore ECDSA P-256 and verifies PC ack signatures.
 * Requires the Phase 3 RLS migration to be applied and a valid Supabase user access token.
 */
object SupabaseRelayClient {
    private val http = OkHttpClient.Builder()
        .connectTimeout(4, TimeUnit.SECONDS)
        .readTimeout(6, TimeUnit.SECONDS)
        .build()

    suspend fun sendCommand(
        config: RemoteConfigStore,
        supabaseUrl: String,
        supabaseAnonKey: String,
        accessToken: String,
        ownerUserId: String,
        action: String,
        payloadJson: String = "{}",
    ): AckResult = withContext(Dispatchers.IO) {
        val pcId = config.pcId ?: return@withContext AckResult("", false, false, "not_paired", "Missing pc_id")
        val pcPub = config.pcSigningPubkeySpkiB64
            ?: return@withContext AckResult("", false, false, "not_paired", "Missing PC signing key")

        val cmdId = UUID.randomUUID().toString()
        val now = System.currentTimeMillis()
        val expires = now + Protocol.DEFAULT_TTL_MS
        val sig = KeystoreCrypto.signDerB64(
            Protocol.commandSigningBytes(cmdId, Protocol.VERSION, config.deviceId, now, expires, action, payloadJson),
        )
        val env = JSONObject()
            .put("cmd_id", cmdId)
            .put("protocol_version", Protocol.VERSION)
            .put("device_id", config.deviceId)
            .put("issued_at_ms", now)
            .put("expires_at_ms", expires)
            .put("action", action)
            .put("payload_json", payloadJson)
            .put("signature", sig)

        val wsUrl = supabaseUrl.trimEnd('/').replaceFirst(Regex("^http"), "ws") +
            "/realtime/v1/websocket?apikey=$supabaseAnonKey&vsn=1.0.0"
        val topic = "realtime:remote:pc:$ownerUserId:$pcId"

        val deferred = CompletableDeferred<String?>()
        val ws = http.newWebSocket(
            Request.Builder().url(wsUrl).build(),
            object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    val join = JSONObject()
                        .put("topic", topic)
                        .put("event", "phx_join")
                        .put(
                            "payload",
                            JSONObject()
                                .put("config", JSONObject().put("broadcast", JSONObject().put("ack", true).put("self", false)).put("private", true))
                                .put("access_token", accessToken),
                        )
                        .put("ref", "1")
                    webSocket.send(join.toString())
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    try {
                        val msg = JSONObject(text)
                        if (msg.optString("event") == "phx_reply" && msg.optString("ref") == "1") {
                            if (msg.optJSONObject("payload")?.optString("status") != "ok") {
                                deferred.complete(null)
                                webSocket.close(1000, "join_failed")
                                return
                            }
                            val bcast = JSONObject()
                                .put("topic", topic)
                                .put("event", "broadcast")
                                .put("payload", JSONObject().put("type", "broadcast").put("event", "cmd").put("payload", env))
                                .put("ref", "2")
                            webSocket.send(bcast.toString())
                        } else if (msg.optString("event") == "broadcast" &&
                            msg.optJSONObject("payload")?.optString("event") == "ack"
                        ) {
                            val data = msg.getJSONObject("payload").getJSONObject("payload")
                            if (data.optString("cmd_id") == cmdId) {
                                deferred.complete(data.toString())
                                webSocket.close(1000, "done")
                            }
                        }
                    } catch (_: Exception) {
                        // ignore malformed messages
                    }
                }

                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    deferred.complete(null)
                }
            },
        )

        val rawAck = try {
            withTimeout(5_500L) { deferred.await() }
        } catch (_: Exception) {
            ws.cancel()
            null
        } ?: return@withContext AckResult(cmdId, false, false, "offline_or_timeout", "PC offline on Supabase")

        try {
            val a = JSONObject(rawAck)
            val rCmdId = a.getString("cmd_id")
            val rVer = a.getInt("protocol_version")
            val rPcId = a.getString("pc_id")
            val rIssued = a.getLong("issued_at_ms")
            val rOk = a.getBoolean("ok")
            val rErrCode = if (a.isNull("error_code")) null else a.getString("error_code")
            val rErrMsg = if (a.isNull("error_message")) null else a.getString("error_message")
            val rData = a.optString("data_json", "")
            val rSig = a.getString("signature")

            val okSig = KeystoreCrypto.verifyPcSignature(
                pcPub,
                Protocol.ackSigningBytes(rCmdId, rVer, rPcId, rIssued, rOk, rErrCode, rData),
                rSig,
            )
            if (!okSig) return@withContext AckResult(rCmdId, false, false, "bad_pc_signature", "PC signature check failed!")
            AckResult(rCmdId, rOk, true, rErrCode, rErrMsg, rData)
        } catch (e: Exception) {
            AckResult(cmdId, false, false, "parse_error", e.message)
        }
    }
}
