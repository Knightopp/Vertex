use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_COMMAND_TTL_MS: i64 = 30_000;
pub const MAX_CLOCK_SKEW_MS: i64 = 30_000;

/// Allowlisted remote actions. No arbitrary shell, path, or argument execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAction {
    Ping,
    GetStats,
    Lock,
    Sleep,
    Restart,
    Shutdown,
    SetVolume,
    ToggleMute,
    MediaKey,
    LaunchApp,
}

impl RemoteAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            RemoteAction::Ping => "ping",
            RemoteAction::GetStats => "get_stats",
            RemoteAction::Lock => "lock",
            RemoteAction::Sleep => "sleep",
            RemoteAction::Restart => "restart",
            RemoteAction::Shutdown => "shutdown",
            RemoteAction::SetVolume => "set_volume",
            RemoteAction::ToggleMute => "toggle_mute",
            RemoteAction::MediaKey => "media_key",
            RemoteAction::LaunchApp => "launch_app",
        }
    }

    pub fn requires_power_permission(&self) -> bool {
        matches!(
            self,
            RemoteAction::Lock | RemoteAction::Sleep | RemoteAction::Restart | RemoteAction::Shutdown
        )
    }

    pub fn is_implemented_phase1(&self) -> bool {
        matches!(self, RemoteAction::Ping | RemoteAction::GetStats | RemoteAction::Lock)
    }
}

/// Command sent from phone -> PC over LAN TLS WebSocket or Supabase Broadcast.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandEnvelope {
    pub cmd_id: String,
    pub protocol_version: u32,
    pub device_id: String,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub action: RemoteAction,
    /// Exact UTF-8 JSON string hashed for signature verification (avoids cross-language canonicalization drift).
    pub payload_json: String,
    /// Base64-encoded ASN.1 DER ECDSA P-256 SHA-256 signature.
    pub signature: String,
}

/// Ack/response sent from PC -> phone over LAN TLS WebSocket or Supabase Broadcast.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AckEnvelope {
    pub cmd_id: String,
    pub protocol_version: u32,
    pub pc_id: String,
    pub issued_at_ms: i64,
    pub ok: bool,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    /// Exact UTF-8 JSON string (e.g. StatsPayload) hashed for PC signature verification.
    pub data_json: String,
    /// Base64-encoded ASN.1 DER ECDSA P-256 SHA-256 signature by the PC identity key.
    pub signature: String,
}

/// Pairing payload encoded into the QR code on the PC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingPayload {
    pub protocol_version: u32,
    pub pc_id: String,
    pub pc_name: String,
    pub lan_addr: String,
    pub tls_cert_sha256: String,
    /// Base64-encoded SPKI DER ECDSA P-256 public key for verifying PC acks/stats.
    pub pc_signing_pubkey_spki_b64: String,
    /// Single-use expiring pairing secret (hex).
    pub secret: String,
    pub expires_at_ms: i64,
}

/// Pairing request sent from phone -> PC during QR pairing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequest {
    pub secret: String,
    pub device_id: String,
    pub device_name: String,
    /// Base64-encoded SPKI DER ECDSA P-256 public key from Android Keystore.
    pub device_pubkey_spki_b64: String,
}

/// Pairing response returned from PC -> phone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairResponse {
    pub ok: bool,
    pub pc_id: String,
    pub pc_signing_pubkey_spki_b64: String,
    pub error: Option<String>,
}

/// System telemetry payload (never wakes RTX 3050 dGPU).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsPayload {
    pub pc_ts_ms: i64,
    pub cpu_percent: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub disk_used_gb: u64,
    pub disk_total_gb: u64,
    pub battery_percent: Option<u8>,
    pub battery_charging: Option<bool>,
    pub uptime_secs: u64,
    pub dgpu_status: String,
}

/// Permission flags granted to a paired device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicePermissions {
    pub allow_stats: bool,
    pub allow_power: bool,
    pub allow_media: bool,
    pub allow_launch: bool,
}

impl Default for DevicePermissions {
    fn default() -> Self {
        Self {
            allow_stats: true,
            allow_power: true,
            allow_media: true,
            allow_launch: true,
        }
    }
}

pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex::encode(hasher.finalize())
}

/// Canonical bytes signed by the phone for a CommandEnvelope.
pub fn command_signing_bytes(cmd: &CommandEnvelope) -> Vec<u8> {
    let payload_hash = sha256_hex(cmd.payload_json.as_bytes());
    format!(
        "v1|cmd|{}|{}|{}|{}|{}|{}|{}",
        cmd.cmd_id,
        cmd.protocol_version,
        cmd.device_id,
        cmd.issued_at_ms,
        cmd.expires_at_ms,
        cmd.action.as_str(),
        payload_hash
    )
    .into_bytes()
}

/// Canonical bytes signed by the PC for an AckEnvelope.
pub fn ack_signing_bytes(
    cmd_id: &str,
    protocol_version: u32,
    pc_id: &str,
    issued_at_ms: i64,
    ok: bool,
    error_code: Option<&str>,
    data_json: &str,
) -> Vec<u8> {
    let data_hash = sha256_hex(data_json.as_bytes());
    format!(
        "v1|ack|{}|{}|{}|{}|{}|{}|{}",
        cmd_id,
        protocol_version,
        pc_id,
        issued_at_ms,
        ok,
        error_code.unwrap_or(""),
        data_hash
    )
    .into_bytes()
}
