use crate::protocol::{PairRequest, PairResponse, PairingPayload, PROTOCOL_VERSION};
use crate::store::{PairedDevice, RemoteStore};
use crate::crypto::import_public_key_spki_b64;
use rand_core::{OsRng, RngCore};
use std::sync::Mutex;

pub const PAIRING_TTL_MS: i64 = 120_000; // 2 minutes

struct ActivePairingSession {
    secret: String,
    expires_at_ms: i64,
    used: bool,
}

/// Manages single-use, expiring QR pairing secrets.
pub struct PairingManager {
    session: Mutex<Option<ActivePairingSession>>,
}

impl Default for PairingManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingManager {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
        }
    }

    pub fn create_session(
        &self,
        pc_id: &str,
        pc_name: &str,
        lan_addr: &str,
        tls_cert_sha256: &str,
        pc_signing_pubkey_spki_b64: &str,
        now_ms: i64,
    ) -> PairingPayload {
        let mut raw = [0u8; 32];
        OsRng.fill_bytes(&mut raw);
        let secret = hex::encode(raw);
        let expires_at_ms = now_ms + PAIRING_TTL_MS;

        *self.session.lock().unwrap() = Some(ActivePairingSession {
            secret: secret.clone(),
            expires_at_ms,
            used: false,
        });

        PairingPayload {
            protocol_version: PROTOCOL_VERSION,
            pc_id: pc_id.to_string(),
            pc_name: pc_name.to_string(),
            lan_addr: lan_addr.to_string(),
            tls_cert_sha256: tls_cert_sha256.to_string(),
            pc_signing_pubkey_spki_b64: pc_signing_pubkey_spki_b64.to_string(),
            secret,
            expires_at_ms,
        }
    }

    pub fn clear_session(&self) {
        *self.session.lock().unwrap() = None;
    }

    /// Constant-time secret check, single-use consumption, and public key validation.
    pub fn complete_pairing(
        &self,
        store: &RemoteStore,
        pc_id: &str,
        pc_signing_pubkey_spki_b64: &str,
        req: &PairRequest,
        now_ms: i64,
    ) -> PairResponse {
        let mut guard = self.session.lock().unwrap();
        let Some(sess) = guard.as_mut() else {
            return PairResponse {
                ok: false,
                pc_id: pc_id.to_string(),
                pc_signing_pubkey_spki_b64: pc_signing_pubkey_spki_b64.to_string(),
                error: Some("no_active_pairing_session".to_string()),
            };
        };

        if sess.used || now_ms > sess.expires_at_ms {
            *guard = None;
            return PairResponse {
                ok: false,
                pc_id: pc_id.to_string(),
                pc_signing_pubkey_spki_b64: pc_signing_pubkey_spki_b64.to_string(),
                error: Some("pairing_expired_or_used".to_string()),
            };
        }

        if !constant_time_eq(sess.secret.as_bytes(), req.secret.trim().as_bytes()) {
            return PairResponse {
                ok: false,
                pc_id: pc_id.to_string(),
                pc_signing_pubkey_spki_b64: pc_signing_pubkey_spki_b64.to_string(),
                error: Some("invalid_pairing_secret".to_string()),
            };
        }

        if import_public_key_spki_b64(&req.device_pubkey_spki_b64).is_err() {
            return PairResponse {
                ok: false,
                pc_id: pc_id.to_string(),
                pc_signing_pubkey_spki_b64: pc_signing_pubkey_spki_b64.to_string(),
                error: Some("invalid_device_pubkey".to_string()),
            };
        }

        // Consume immediately (single-use)
        sess.used = true;
        *guard = None;
        drop(guard);

        let dev = PairedDevice {
            device_id: req.device_id.clone(),
            device_name: req.device_name.clone(),
            pubkey_spki_b64: req.device_pubkey_spki_b64.clone(),
            permissions: Default::default(),
            paired_at_ms: now_ms,
            last_seen_ms: Some(now_ms),
            revoked_at_ms: None,
        };

        if let Err(e) = store.upsert_device(&dev) {
            return PairResponse {
                ok: false,
                pc_id: pc_id.to_string(),
                pc_signing_pubkey_spki_b64: pc_signing_pubkey_spki_b64.to_string(),
                error: Some(format!("store_error: {e}")),
            };
        }

        let _ = store.append_audit(
            now_ms,
            Some(&req.device_id),
            None,
            "pair_device",
            "lan",
            true,
            Some(&req.device_name),
        );

        PairResponse {
            ok: true,
            pc_id: pc_id.to_string(),
            pc_signing_pubkey_spki_b64: pc_signing_pubkey_spki_b64.to_string(),
            error: None,
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
