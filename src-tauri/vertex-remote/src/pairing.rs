use crate::crypto::import_public_key_spki_b64;
use crate::protocol::{sha256_hex, PairRequest, PairResponse, PairingPayload, PROTOCOL_VERSION};
use crate::store::{PairedDevice, RemoteStore};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub const PAIRING_TTL_MS: i64 = 300_000; // 5 minutes for human-entered PIN
pub const MAX_PAIRING_ATTEMPTS: u32 = 5;

const CROCKFORD_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Generates a short permanent PC Device Code formatted as `VTX-XXXX-XXXX` (40 bits entropy).
pub fn generate_pc_code() -> String {
    let mut raw = [0u8; 8];
    OsRng.fill_bytes(&mut raw);
    let mut chars = [b'0'; 8];
    for (i, b) in raw.iter().enumerate() {
        chars[i] = CROCKFORD_ALPHABET[(*b as usize) % CROCKFORD_ALPHABET.len()];
    }
    let s = std::str::from_utf8(&chars).unwrap_or("00000000");
    format!("VTX-{}-{}", &s[0..4], &s[4..8])
}

/// Generates a 6-digit numeric one-time pairing PIN.
pub fn generate_pairing_pin() -> String {
    let mut raw = [0u8; 4];
    OsRng.fill_bytes(&mut raw);
    let n = u32::from_le_bytes(raw) % 1_000_000;
    format!("{n:06}")
}

/// Computes a matching 6-digit SAS verification code from cert/key fingerprints + PIN
/// so both PC and phone can visually confirm there is no MITM during pairing.
pub fn compute_sas_code(
    tls_cert_sha256: &str,
    pc_pubkey_spki_b64: &str,
    device_pubkey_spki_b64: &str,
    pin: &str,
) -> String {
    let material = format!(
        "vtx-sas-v1|{}|{}|{}|{}",
        tls_cert_sha256.trim().to_lowercase(),
        pc_pubkey_spki_b64.trim(),
        device_pubkey_spki_b64.trim(),
        pin.trim()
    );
    let hex_hash = sha256_hex(material.as_bytes());
    let num = u32::from_str_radix(&hex_hash[0..8], 16).unwrap_or(0) % 1_000_000;
    format!("{num:06}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortCodePairingSession {
    pub pc_code: String,
    pub pin: String,
    pub expires_at_ms: i64,
    pub attempts_left: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPairingRequest {
    pub device_id: String,
    pub device_name: String,
    pub device_pubkey_spki_b64: String,
    pub sas_code: String,
    pub transport: String,
    pub requested_at_ms: i64,
}

struct ActivePairingSession {
    secret: String,
    pin: String,
    expires_at_ms: i64,
    attempts: u32,
    used: bool,
}

/// Manages both QR single-use secrets and short-code PIN + PC-approval pairing.
pub struct PairingManager {
    session: Mutex<Option<ActivePairingSession>>,
    pending: Mutex<Vec<PendingPairingRequest>>,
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
            pending: Mutex::new(Vec::new()),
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
        let pin = generate_pairing_pin();
        let expires_at_ms = now_ms + PAIRING_TTL_MS;

        *self.session.lock().unwrap() = Some(ActivePairingSession {
            secret: secret.clone(),
            pin,
            expires_at_ms,
            attempts: 0,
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

    pub fn create_pin_session(&self, pc_code: &str, now_ms: i64) -> ShortCodePairingSession {
        let mut raw = [0u8; 32];
        OsRng.fill_bytes(&mut raw);
        let secret = hex::encode(raw);
        let pin = generate_pairing_pin();
        let expires_at_ms = now_ms + PAIRING_TTL_MS;

        *self.session.lock().unwrap() = Some(ActivePairingSession {
            secret,
            pin: pin.clone(),
            expires_at_ms,
            attempts: 0,
            used: false,
        });
        self.pending.lock().unwrap().clear();

        ShortCodePairingSession {
            pc_code: pc_code.to_string(),
            pin,
            expires_at_ms,
            attempts_left: MAX_PAIRING_ATTEMPTS,
        }
    }

    pub fn active_pin_session(&self, pc_code: &str, now_ms: i64) -> Option<ShortCodePairingSession> {
        let guard = self.session.lock().unwrap();
        let sess = guard.as_ref()?;
        if sess.used || now_ms > sess.expires_at_ms {
            return None;
        }
        Some(ShortCodePairingSession {
            pc_code: pc_code.to_string(),
            pin: sess.pin.clone(),
            expires_at_ms: sess.expires_at_ms,
            attempts_left: MAX_PAIRING_ATTEMPTS.saturating_sub(sess.attempts),
        })
    }

    pub fn list_pending(&self) -> Vec<PendingPairingRequest> {
        self.pending.lock().unwrap().clone()
    }

    /// Validates the 6-digit PIN (rate-limited to 5 attempts) and queues a pending approval
    /// displaying the matching 6-digit SAS verification code on the PC.
    pub fn submit_pin_request(
        &self,
        tls_cert_sha256: &str,
        pc_pubkey_spki_b64: &str,
        pin: &str,
        device_id: &str,
        device_name: &str,
        device_pubkey_spki_b64: &str,
        transport: &str,
        now_ms: i64,
    ) -> Result<PendingPairingRequest, String> {
        if import_public_key_spki_b64(device_pubkey_spki_b64).is_err() {
            return Err("invalid_device_pubkey".to_string());
        }

        let mut guard = self.session.lock().unwrap();
        let Some(sess) = guard.as_mut() else {
            return Err("no_active_pairing_pin".to_string());
        };
        if sess.used || now_ms > sess.expires_at_ms {
            *guard = None;
            return Err("pairing_pin_expired".to_string());
        }
        if !constant_time_eq(sess.pin.as_bytes(), pin.trim().as_bytes()) {
            sess.attempts += 1;
            if sess.attempts >= MAX_PAIRING_ATTEMPTS {
                *guard = None;
                return Err("pairing_pin_locked_out".to_string());
            }
            return Err("invalid_pairing_pin".to_string());
        }

        let sas_code = compute_sas_code(
            tls_cert_sha256,
            pc_pubkey_spki_b64,
            device_pubkey_spki_b64,
            &sess.pin,
        );
        let req = PendingPairingRequest {
            device_id: device_id.to_string(),
            device_name: device_name.to_string(),
            device_pubkey_spki_b64: device_pubkey_spki_b64.to_string(),
            sas_code,
            transport: transport.to_string(),
            requested_at_ms: now_ms,
        };

        drop(guard);
        let mut pend = self.pending.lock().unwrap();
        pend.retain(|p| p.device_id != device_id);
        pend.push(req.clone());
        Ok(req)
    }

    /// Approves a pending device on the PC, permanently pinning its public key and consuming the PIN.
    pub fn approve_pending(
        &self,
        store: &RemoteStore,
        device_id: &str,
        now_ms: i64,
    ) -> Result<PairedDevice, String> {
        let mut pend = self.pending.lock().unwrap();
        let Some(pos) = pend.iter().position(|p| p.device_id == device_id) else {
            return Err("pending_device_not_found".to_string());
        };
        let req = pend.remove(pos);
        drop(pend);

        let dev = PairedDevice {
            device_id: req.device_id.clone(),
            device_name: req.device_name.clone(),
            pubkey_spki_b64: req.device_pubkey_spki_b64,
            permissions: Default::default(),
            paired_at_ms: now_ms,
            last_seen_ms: Some(now_ms),
            revoked_at_ms: None,
        };
        store.upsert_device(&dev).map_err(|e| e.to_string())?;
        let _ = store.append_audit(
            now_ms,
            Some(&dev.device_id),
            None,
            "pair_device_pin",
            &req.transport,
            true,
            Some(&dev.device_name),
        );

        // Consume active PIN session immediately (single-use)
        *self.session.lock().unwrap() = None;
        self.pending.lock().unwrap().clear();
        Ok(dev)
    }

    pub fn reject_pending(&self, device_id: &str) -> bool {
        let mut pend = self.pending.lock().unwrap();
        let before = pend.len();
        pend.retain(|p| p.device_id != device_id);
        pend.len() != before
    }

    pub fn clear_session(&self) {
        *self.session.lock().unwrap() = None;
        self.pending.lock().unwrap().clear();
    }

    /// Constant-time secret check, single-use consumption, and public key validation (QR flow).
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
