package com.vertex.remote.core

/**
 * Shared transport router: tries LAN TLS WebSocket first, then falls back to Supabase Broadcast
 * when Supabase credentials are configured.
 */
object RemoteRouter {
    data class SupabaseConfig(
        val url: String,
        val anonKey: String,
        val accessToken: String,
        val ownerUserId: String,
    )

    suspend fun sendCommand(
        config: RemoteConfigStore,
        action: String,
        payloadJson: String = "{}",
        supabase: SupabaseConfig? = null,
    ): Pair<AckResult, String> {
        val lan = LanClient.sendCommand(config, action, payloadJson)
        if (lan.verifiedPcSignature || supabase == null) {
            return lan to "lan"
        }
        // Only fall back to Supabase on unreachable/timeout — never retry a signature/policy rejection.
        if (lan.errorCode != "offline_or_timeout") {
            return lan to "lan"
        }
        val supa = SupabaseRelayClient.sendCommand(
            config = config,
            supabaseUrl = supabase.url,
            supabaseAnonKey = supabase.anonKey,
            accessToken = supabase.accessToken,
            ownerUserId = supabase.ownerUserId,
            action = action,
            payloadJson = payloadJson,
        )
        return supa to "supabase"
    }
}
