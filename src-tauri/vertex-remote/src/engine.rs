use crate::crypto::{
    export_private_key_pkcs8_der, export_public_key_spki_b64, generate_p256_keypair,
    import_private_key_pkcs8_der, sign_der_b64, verify_der_b64,
};
use crate::dpapi;
use crate::executors::{self, MediaKeyAction};
use crate::pairing::{generate_pc_code, PairingManager, PendingPairingRequest, ShortCodePairingSession};
use crate::protocol::{
    ack_signing_bytes, command_signing_bytes, AckEnvelope, CommandEnvelope, PairRequest,
    PairResponse, PairingPayload, RemoteAction, MAX_CLOCK_SKEW_MS, MAX_COMMAND_TTL_MS,
    PROTOCOL_VERSION,
};
use crate::stats::collect_stats;
use crate::store::{AllowlistedApp, AuditLogEntry, PairedDevice, RemoteStore};
use chrono::Utc;
use p256::ecdsa::SigningKey;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const RATE_LIMIT_WINDOW_MS: i64 = 10_000;
const RATE_LIMIT_MAX_CMDS: usize = 20;

const KV_PC_ID: &str = "pc_id";
const KV_PC_CODE: &str = "pc_code";
const KV_PC_SIGNING_KEY_DPAPI: &str = "pc_signing_key_dpapi";
const KV_ENABLED: &str = "enabled";

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// Core shared command engine used identically by LAN TLS WebSocket and Supabase Broadcast.
pub struct CommandEngine {
    pub pc_id: String,
    pub pc_code: String,
    pub pc_name: String,
    signing_key: SigningKey,
    pub signing_pubkey_spki_b64: String,
    pub store: Mutex<RemoteStore>,
    pub pairing: PairingManager,
    rate_limits: Mutex<HashMap<String, VecDeque<i64>>>,
}

impl CommandEngine {
    /// Opens (or initializes) the persistent engine store at `db_path`.
    pub fn open(db_path: &Path, pc_name: String) -> Result<Arc<Self>, String> {
        let store = RemoteStore::open(db_path).map_err(|e| format!("open store: {e}"))?;
        Self::from_store(store, pc_name)
    }

    /// In-memory engine for tests.
    pub fn open_in_memory(pc_name: String) -> Result<Arc<Self>, String> {
        let store = RemoteStore::open_in_memory().map_err(|e| format!("open mem store: {e}"))?;
        Self::from_store(store, pc_name)
    }

    fn from_store(store: RemoteStore, pc_name: String) -> Result<Arc<Self>, String> {
        let pc_id = match store.get_kv(KV_PC_ID).map_err(|e| e.to_string())? {
            Some(bytes) => String::from_utf8(bytes).map_err(|e| e.to_string())?,
            None => {
                let id = Uuid::new_v4().to_string();
                store
                    .set_kv(KV_PC_ID, id.as_bytes())
                    .map_err(|e| e.to_string())?;
                id
            }
        };

        let pc_code = match store.get_kv(KV_PC_CODE).map_err(|e| e.to_string())? {
            Some(bytes) => String::from_utf8(bytes).map_err(|e| e.to_string())?,
            None => {
                let code = generate_pc_code();
                store
                    .set_kv(KV_PC_CODE, code.as_bytes())
                    .map_err(|e| e.to_string())?;
                code
            }
        };

        let signing_key = match store
            .get_kv(KV_PC_SIGNING_KEY_DPAPI)
            .map_err(|e| e.to_string())?
        {
            Some(blob) => {
                let der = dpapi::unprotect_bytes(&blob)?;
                import_private_key_pkcs8_der(&der).map_err(|e| e.to_string())?
            }
            None => {
                let key = generate_p256_keypair();
                let der = export_private_key_pkcs8_der(&key).map_err(|e| e.to_string())?;
                let blob = dpapi::protect_bytes(&der)?;
                store
                    .set_kv(KV_PC_SIGNING_KEY_DPAPI, &blob)
                    .map_err(|e| e.to_string())?;
                key
            }
        };

        let signing_pubkey_spki_b64 =
            export_public_key_spki_b64(signing_key.verifying_key()).map_err(|e| e.to_string())?;

        Ok(Arc::new(Self {
            pc_id,
            pc_code,
            pc_name,
            signing_key,
            signing_pubkey_spki_b64,
            store: Mutex::new(store),
            pairing: PairingManager::new(),
            rate_limits: Mutex::new(HashMap::new()),
        }))
    }

    pub fn is_enabled(&self) -> bool {
        let store = self.store.lock().unwrap();
        matches!(store.get_kv(KV_ENABLED), Ok(Some(v)) if v == b"1")
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        let store = self.store.lock().unwrap();
        store
            .set_kv(KV_ENABLED, if enabled { b"1" } else { b"0" })
            .map_err(|e| e.to_string())
    }

    pub fn create_pairing_payload(
        &self,
        lan_addr: &str,
        tls_cert_sha256: &str,
    ) -> PairingPayload {
        self.pairing.create_session(
            &self.pc_id,
            &self.pc_name,
            lan_addr,
            tls_cert_sha256,
            &self.signing_pubkey_spki_b64,
            now_ms(),
        )
    }

    pub fn complete_pairing(&self, req: &PairRequest) -> PairResponse {
        let store = self.store.lock().unwrap();
        self.pairing.complete_pairing(
            &store,
            &self.pc_id,
            &self.signing_pubkey_spki_b64,
            req,
            now_ms(),
        )
    }

    pub fn create_pin_pairing(&self) -> ShortCodePairingSession {
        self.pairing.create_pin_session(&self.pc_code, now_ms())
    }

    pub fn active_pin_pairing(&self) -> Option<ShortCodePairingSession> {
        self.pairing.active_pin_session(&self.pc_code, now_ms())
    }

    pub fn list_pending_pairings(&self) -> Vec<PendingPairingRequest> {
        self.pairing.list_pending()
    }

    pub fn submit_pin_pairing(
        &self,
        tls_cert_sha256: &str,
        pin: &str,
        device_id: &str,
        device_name: &str,
        device_pubkey_spki_b64: &str,
        transport: &str,
    ) -> Result<PendingPairingRequest, String> {
        self.pairing.submit_pin_request(
            tls_cert_sha256,
            &self.signing_pubkey_spki_b64,
            pin,
            device_id,
            device_name,
            device_pubkey_spki_b64,
            transport,
            now_ms(),
        )
    }

    pub fn approve_pending_pairing(&self, device_id: &str) -> Result<PairedDevice, String> {
        let store = self.store.lock().unwrap();
        self.pairing.approve_pending(&store, device_id, now_ms())
    }

    pub fn reject_pending_pairing(&self, device_id: &str) -> bool {
        self.pairing.reject_pending(device_id)
    }

    pub fn list_devices(&self) -> Vec<PairedDevice> {
        self.store
            .lock()
            .unwrap()
            .list_devices()
            .unwrap_or_default()
    }

    pub fn revoke_device(&self, device_id: &str) -> Result<bool, String> {
        let ts = now_ms();
        let store = self.store.lock().unwrap();
        let revoked = store.revoke_device(device_id, ts).map_err(|e| e.to_string())?;
        let _ = store.append_audit(
            ts,
            Some(device_id),
            None,
            "revoke_device",
            "local_ui",
            revoked,
            None,
        );
        Ok(revoked)
    }

    pub fn list_audit(&self, limit: u32) -> Vec<AuditLogEntry> {
        self.store
            .lock()
            .unwrap()
            .list_audit(limit)
            .unwrap_or_default()
    }

    pub fn approve_app(&self, app: AllowlistedApp) -> Result<(), String> {
        let store = self.store.lock().unwrap();
        store.approve_app(&app).map_err(|e| e.to_string())
    }

    pub fn remove_allowlisted_app(&self, app_id: &str) -> Result<bool, String> {
        let store = self.store.lock().unwrap();
        store
            .remove_allowlisted_app(app_id)
            .map_err(|e| e.to_string())
    }

    pub fn list_allowlisted_apps(&self) -> Vec<AllowlistedApp> {
        self.store
            .lock()
            .unwrap()
            .list_allowlisted_apps()
            .unwrap_or_default()
    }

    /// Sign an AckEnvelope using the PC identity key so the phone can verify authenticity.
    pub fn sign_ack(
        &self,
        cmd_id: &str,
        ok: bool,
        error_code: Option<&str>,
        error_message: Option<&str>,
        data_json: String,
        ts_ms: i64,
    ) -> AckEnvelope {
        let canonical = ack_signing_bytes(
            cmd_id,
            PROTOCOL_VERSION,
            &self.pc_id,
            ts_ms,
            ok,
            error_code,
            &data_json,
        );
        let signature = sign_der_b64(&self.signing_key, &canonical);
        AckEnvelope {
            cmd_id: cmd_id.to_string(),
            protocol_version: PROTOCOL_VERSION,
            pc_id: self.pc_id.clone(),
            issued_at_ms: ts_ms,
            ok,
            error_code: error_code.map(str::to_string),
            error_message: error_message.map(str::to_string),
            data_json,
            signature,
        }
    }

    fn check_rate_limit(&self, device_id: &str, ts_ms: i64) -> bool {
        let mut map = self.rate_limits.lock().unwrap();
        let queue = map.entry(device_id.to_string()).or_default();
        while let Some(&front) = queue.front() {
            if ts_ms - front > RATE_LIMIT_WINDOW_MS {
                queue.pop_front();
            } else {
                break;
            }
        }
        if queue.len() >= RATE_LIMIT_MAX_CMDS {
            return false;
        }
        queue.push_back(ts_ms);
        true
    }

    /// Processes a signed CommandEnvelope identically for LAN and Supabase transports.
    /// Every error returns a PC-signed AckEnvelope so the phone can verify the rejection.
    pub fn handle_command(&self, cmd: &CommandEnvelope, transport: &str) -> AckEnvelope {
        self.handle_command_with_executor(cmd, transport, default_lock_executor)
    }

    pub fn handle_command_with_executor<F>(
        &self,
        cmd: &CommandEnvelope,
        transport: &str,
        lock_exec: F,
    ) -> AckEnvelope
    where
        F: FnOnce() -> Result<(), String>,
    {
        let ts = now_ms();

        // 1. Protocol version
        if cmd.protocol_version != PROTOCOL_VERSION {
            return self.reject(cmd, transport, ts, "bad_protocol_version", "Unsupported protocol version");
        }

        // 2. Non-empty command ID & bounded TTL / clock skew check
        if cmd.cmd_id.trim().is_empty() || cmd.cmd_id.len() > 128 {
            return self.reject(cmd, transport, ts, "invalid_cmd_id", "Invalid command ID");
        }
        if cmd.expires_at_ms <= cmd.issued_at_ms || cmd.expires_at_ms - cmd.issued_at_ms > MAX_COMMAND_TTL_MS {
            return self.reject(cmd, transport, ts, "invalid_ttl", "Command TTL out of allowed bounds");
        }
        if cmd.issued_at_ms > ts + MAX_CLOCK_SKEW_MS {
            return self.reject(cmd, transport, ts, "clock_skew", "Device clock is ahead of PC clock");
        }
        if ts > cmd.expires_at_ms + MAX_CLOCK_SKEW_MS {
            return self.reject(cmd, transport, ts, "expired", "Command has expired");
        }

        // 3. Lookup paired device & check revocation (drop store lock before calling reject!)
        let device_opt = {
            let store = self.store.lock().unwrap();
            let _ = store.prune_expired_commands(ts - MAX_CLOCK_SKEW_MS);
            store.get_device(&cmd.device_id).ok().flatten()
        };
        let Some(device) = device_opt else {
            return self.reject(cmd, transport, ts, "unknown_device", "Device is not paired");
        };
        if device.revoked_at_ms.is_some() {
            return self.reject(cmd, transport, ts, "device_revoked", "Device has been revoked");
        }

        // 4. Rate limit
        if !self.check_rate_limit(&cmd.device_id, ts) {
            return self.reject(cmd, transport, ts, "rate_limited", "Too many commands; slow down");
        }

        // 5. Verify ECDSA P-256 signature against paired device public key
        let canonical = command_signing_bytes(cmd);
        if verify_der_b64(&device.pubkey_spki_b64, &canonical, &cmd.signature).is_err() {
            return self.reject(cmd, transport, ts, "invalid_signature", "Signature verification failed");
        }

        // 6. Persisted replay / duplicate protection
        let replay_result = {
            let store = self.store.lock().unwrap();
            let res = store.record_command_id(&cmd.cmd_id, cmd.expires_at_ms, ts);
            if matches!(res, Ok(true)) {
                let _ = store.touch_device(&cmd.device_id, ts);
            }
            res
        };
        match replay_result {
            Ok(true) => {}
            Ok(false) => {
                return self.reject(cmd, transport, ts, "replayed_command", "Duplicate command ID");
            }
            Err(e) => {
                return self.reject(cmd, transport, ts, "store_error", &e.to_string());
            }
        }

        // 7. Permission check
        let permitted = match cmd.action {
            RemoteAction::Ping => true,
            RemoteAction::GetStats => device.permissions.allow_stats,
            RemoteAction::Lock
            | RemoteAction::Sleep
            | RemoteAction::Restart
            | RemoteAction::Shutdown => device.permissions.allow_power,
            RemoteAction::SetVolume | RemoteAction::ToggleMute | RemoteAction::MediaKey => {
                device.permissions.allow_media
            }
            RemoteAction::LaunchApp => device.permissions.allow_launch,
        };
        if !permitted {
            return self.reject(cmd, transport, ts, "permission_denied", "Action not allowed for device");
        }

        // 8. Dispatch allowlisted command (all MVP actions)
        let result: Result<String, (&str, String)> = match cmd.action {
            RemoteAction::Ping => Ok(serde_json::json!({ "pc_ts_ms": ts }).to_string()),
            RemoteAction::GetStats => {
                let stats = collect_stats(ts);
                serde_json::to_string(&stats)
                    .map_err(|e| ("serialize_error", e.to_string()))
            }
            RemoteAction::Lock => lock_exec()
                .map(|_| r#"{"locked":true}"#.to_string())
                .map_err(|e| ("exec_error", e)),
            RemoteAction::Sleep => executors::sleep_pc()
                .map(|_| r#"{"sleeping":true}"#.to_string())
                .map_err(|e| ("exec_error", e)),
            RemoteAction::Restart => executors::restart_pc()
                .map(|_| r#"{"restarting":true}"#.to_string())
                .map_err(|e| ("exec_error", e)),
            RemoteAction::Shutdown => executors::shutdown_pc()
                .map(|_| r#"{"shutting_down":true}"#.to_string())
                .map_err(|e| ("exec_error", e)),
            RemoteAction::SetVolume => {
                let parsed: Result<serde_json::Value, _> = serde_json::from_str(&cmd.payload_json);
                let level = parsed
                    .ok()
                    .and_then(|v| v.get("level").and_then(|n| n.as_f64()))
                    .map(|n| n as f32);
                match level {
                    Some(lvl) => executors::set_volume(lvl)
                        .map(|applied| serde_json::json!({ "level": applied }).to_string())
                        .map_err(|e| ("exec_error", e)),
                    None => Err(("invalid_payload", "Expected {\"level\": 0..100}".to_string())),
                }
            }
            RemoteAction::ToggleMute => executors::toggle_mute()
                .map(|muted| serde_json::json!({ "muted": muted }).to_string())
                .map_err(|e| ("exec_error", e)),
            RemoteAction::MediaKey => {
                let parsed: Result<serde_json::Value, _> = serde_json::from_str(&cmd.payload_json);
                let key_str = parsed
                    .ok()
                    .and_then(|v| v.get("key").and_then(|k| k.as_str()).map(str::to_string));
                match key_str.and_then(|k| MediaKeyAction::parse(&k).ok()) {
                    Some(key) => executors::send_media_key(key)
                        .map(|_| r#"{"sent":true}"#.to_string())
                        .map_err(|e| ("exec_error", e)),
                    None => Err((
                        "invalid_payload",
                        "Expected {\"key\": \"play_pause|next|prev|stop\"}".to_string(),
                    )),
                }
            }
            RemoteAction::LaunchApp => {
                // Only `app_id` is ever read; any `path`/`args` fields in payload_json are strictly ignored.
                let parsed: Result<serde_json::Value, _> = serde_json::from_str(&cmd.payload_json);
                let app_id = parsed
                    .ok()
                    .and_then(|v| v.get("app_id").and_then(|k| k.as_str()).map(str::to_string));
                let Some(app_id) = app_id else {
                    return self.reject(cmd, transport, ts, "invalid_payload", "Expected {\"app_id\": \"...\"}");
                };
                let app_opt = self
                    .store
                    .lock()
                    .unwrap()
                    .get_allowlisted_app(&app_id)
                    .ok()
                    .flatten();
                let Some(app) = app_opt else {
                    return self.reject(
                        cmd,
                        transport,
                        ts,
                        "app_not_allowlisted",
                        "App ID is not approved on this PC",
                    );
                };
                executors::launch_allowlisted_app(&app)
                    .map(|_| serde_json::json!({ "launched": app.app_id, "title": app.title }).to_string())
                    .map_err(|e| ("exec_error", e))
            }
        };

        let store = self.store.lock().unwrap();
        match result {
            Ok(data_json) => {
                let _ = store.append_audit(
                    ts,
                    Some(&cmd.device_id),
                    Some(&cmd.cmd_id),
                    cmd.action.as_str(),
                    transport,
                    true,
                    None,
                );
                self.sign_ack(&cmd.cmd_id, true, None, None, data_json, ts)
            }
            Err((code, msg)) => {
                let _ = store.append_audit(
                    ts,
                    Some(&cmd.device_id),
                    Some(&cmd.cmd_id),
                    cmd.action.as_str(),
                    transport,
                    false,
                    Some(&msg),
                );
                self.sign_ack(&cmd.cmd_id, false, Some(code), Some(&msg), String::new(), ts)
            }
        }
    }

    fn reject(
        &self,
        cmd: &CommandEnvelope,
        transport: &str,
        ts: i64,
        code: &str,
        msg: &str,
    ) -> AckEnvelope {
        let store = self.store.lock().unwrap();
        let _ = store.append_audit(
            ts,
            Some(&cmd.device_id),
            Some(&cmd.cmd_id),
            cmd.action.as_str(),
            transport,
            false,
            Some(code),
        );
        self.sign_ack(&cmd.cmd_id, false, Some(code), Some(msg), String::new(), ts)
    }
}

fn default_lock_executor() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::Shutdown::LockWorkStation;
        unsafe {
            LockWorkStation().map_err(|e| format!("LockWorkStation failed: {e}"))?;
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("LockWorkStation only supported on Windows".to_string())
    }
}
