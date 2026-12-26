package com.vertex.remote.core

import android.content.Context
import java.util.UUID

/**
 * Local pairing & status store. Keeps non-secret config plus pinned cert/key fingerprints.
 * Private keys never touch SharedPreferences — they stay exclusively in Android Keystore.
 */
class RemoteConfigStore(context: Context) {
    private val prefs = context.getSharedPreferences("vertex_remote_cfg", Context.MODE_PRIVATE)

    val deviceId: String
        get() {
            val existing = prefs.getString("device_id", null)
            if (existing != null) return existing
            val id = "android-${UUID.randomUUID()}"
            prefs.edit().putString("device_id", id).apply()
            return id
        }

    var pcId: String?
        get() = prefs.getString("pc_id", null)
        set(value) = prefs.edit().putString("pc_id", value).apply()

    var pcName: String
        get() = prefs.getString("pc_name", "Vertex PC") ?: "Vertex PC"
        set(value) = prefs.edit().putString("pc_name", value).apply()

    var lanAddr: String?
        get() = prefs.getString("lan_addr", null)
        set(value) = prefs.edit().putString("lan_addr", value).apply()

    var tlsCertSha256: String?
        get() = prefs.getString("tls_cert_sha256", null)
        set(value) = prefs.edit().putString("tls_cert_sha256", value).apply()

    var pcSigningPubkeySpkiB64: String?
        get() = prefs.getString("pc_signing_pubkey_spki_b64", null)
        set(value) = prefs.edit().putString("pc_signing_pubkey_spki_b64", value).apply()

    var lastStatus: String
        get() = prefs.getString("last_status", "Not paired") ?: "Not paired"
        set(value) = prefs.edit().putString("last_status", value).apply()

    var lastUpdatedMs: Long
        get() = prefs.getLong("last_updated_ms", 0L)
        set(value) = prefs.edit().putLong("last_updated_ms", value).apply()

    var lastStatsSummary: String
        get() = prefs.getString("last_stats_summary", "—") ?: "—"
        set(value) = prefs.edit().putString("last_stats_summary", value).apply()

    val isPaired: Boolean
        get() = !lanAddr.isNullOrBlank() && !tlsCertSha256.isNullOrBlank() && !pcSigningPubkeySpkiB64.isNullOrBlank()

    fun savePairing(p: PairingPayload) {
        prefs.edit()
            .putString("pc_id", p.pcId)
            .putString("pc_name", p.pcName)
            .putString("lan_addr", p.lanAddr)
            .putString("tls_cert_sha256", p.tlsCertSha256)
            .putString("pc_signing_pubkey_spki_b64", p.pcSigningPubkeySpkiB64)
            .putString("last_status", "Paired (LAN)")
            .putLong("last_updated_ms", System.currentTimeMillis())
            .apply()
    }

    fun clearPairing() {
        prefs.edit()
            .remove("pc_id")
            .remove("lan_addr")
            .remove("tls_cert_sha256")
            .remove("pc_signing_pubkey_spki_b64")
            .putString("last_status", "Not paired")
            .apply()
    }

    fun appendLog(line: String) {
        val current = prefs.getString("cmd_log", "") ?: ""
        val lines = (listOf(line) + current.lines().filter { it.isNotBlank() }).take(30)
        prefs.edit().putString("cmd_log", lines.joinToString("\n")).apply()
    }

    fun getLog(): List<String> =
        (prefs.getString("cmd_log", "") ?: "").lines().filter { it.isNotBlank() }
}
