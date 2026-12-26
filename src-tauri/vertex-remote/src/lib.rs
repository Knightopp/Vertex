pub mod crypto;
pub mod dpapi;
pub mod engine;
pub mod executors;
pub mod live_view;
pub mod pairing;
pub mod protocol;
pub mod server_tls;
pub mod stats;
pub mod store;

pub use engine::{now_ms, CommandEngine};
pub use live_view::{detect_live_view_status, LiveViewStatus};
pub use protocol::{
    AckEnvelope, CommandEnvelope, DevicePermissions, PairRequest, PairResponse, PairingPayload,
    RemoteAction, StatsPayload, PROTOCOL_VERSION,
};
pub use server_tls::{start_lan_server, TlsServerHandle, DEFAULT_LAN_PORT};
pub use store::{AllowlistedApp, AuditLogEntry, PairedDevice, RemoteStore};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{export_public_key_spki_b64, generate_p256_keypair, sign_der_b64, verify_der_b64};
    use crate::protocol::{ack_signing_bytes, command_signing_bytes};
    use crate::stats::collect_stats;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn make_signed_cmd(
        key: &p256::ecdsa::SigningKey,
        device_id: &str,
        cmd_id: &str,
        action: RemoteAction,
        issued_at_ms: i64,
        expires_at_ms: i64,
        payload_json: &str,
    ) -> CommandEnvelope {
        let mut cmd = CommandEnvelope {
            cmd_id: cmd_id.to_string(),
            protocol_version: PROTOCOL_VERSION,
            device_id: device_id.to_string(),
            issued_at_ms,
            expires_at_ms,
            action,
            payload_json: payload_json.to_string(),
            signature: String::new(),
        };
        let msg = command_signing_bytes(&cmd);
        cmd.signature = sign_der_b64(key, &msg);
        cmd
    }

    fn verify_ack(pc_pubkey: &str, ack: &AckEnvelope) -> bool {
        let msg = ack_signing_bytes(
            &ack.cmd_id,
            ack.protocol_version,
            &ack.pc_id,
            ack.issued_at_ms,
            ack.ok,
            ack.error_code.as_deref(),
            &ack.data_json,
        );
        verify_der_b64(pc_pubkey, &msg, &ack.signature).is_ok()
    }

    #[test]
    fn pairing_signed_lock_replay_and_revocation() {
        let engine = CommandEngine::open_in_memory("TestPC".into()).unwrap();
        let phone_key = generate_p256_keypair();
        let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();

        // 1. Pair using single-use QR secret
        let qr = engine.create_pairing_payload("127.0.0.1:18443", "deadbeef");
        let pair_res = engine.complete_pairing(&PairRequest {
            secret: qr.secret.clone(),
            device_id: "phone-1".into(),
            device_name: "Realme C63".into(),
            device_pubkey_spki_b64: phone_pub,
        });
        assert!(pair_res.ok);

        // Secret cannot be reused
        let pair_res2 = engine.complete_pairing(&PairRequest {
            secret: qr.secret,
            device_id: "phone-2".into(),
            device_name: "Rogue".into(),
            device_pubkey_spki_b64: pair_res.pc_signing_pubkey_spki_b64.clone(),
        });
        assert!(!pair_res2.ok);
        assert_eq!(pair_res2.error.as_deref(), Some("no_active_pairing_session"));

        // 2. Execute signed Lock command & verify PC signature on ack
        let ts = now_ms();
        let locked = Arc::new(AtomicBool::new(false));
        let locked_flag = locked.clone();
        let cmd = make_signed_cmd(&phone_key, "phone-1", "cmd-001", RemoteAction::Lock, ts, ts + 15_000, "{}");
        let ack = engine.handle_command_with_executor(&cmd, "lan", move || {
            locked_flag.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert!(ack.ok);
        assert!(locked.load(Ordering::SeqCst));
        assert!(verify_ack(&qr.pc_signing_pubkey_spki_b64, &ack));

        // 3. Replay rejected
        let replay_ack = engine.handle_command_with_executor(&cmd, "lan", || Ok(()));
        assert!(!replay_ack.ok);
        assert_eq!(replay_ack.error_code.as_deref(), Some("replayed_command"));
        assert!(verify_ack(&qr.pc_signing_pubkey_spki_b64, &replay_ack));

        // 4. Revoked device rejected
        assert!(engine.revoke_device("phone-1").unwrap());
        let cmd2 = make_signed_cmd(&phone_key, "phone-1", "cmd-002", RemoteAction::Ping, ts, ts + 15_000, "{}");
        let revoked_ack = engine.handle_command(&cmd2, "lan");
        assert!(!revoked_ack.ok);
        assert_eq!(revoked_ack.error_code.as_deref(), Some("device_revoked"));
    }

    #[test]
    fn rejects_bad_signature_and_clock_skew_and_expired() {
        let engine = CommandEngine::open_in_memory("TestPC".into()).unwrap();
        let phone_key = generate_p256_keypair();
        let rogue_key = generate_p256_keypair();
        let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();

        let qr = engine.create_pairing_payload("127.0.0.1:18443", "deadbeef");
        assert!(engine
            .complete_pairing(&PairRequest {
                secret: qr.secret,
                device_id: "phone-1".into(),
                device_name: "Realme C63".into(),
                device_pubkey_spki_b64: phone_pub,
            })
            .ok);

        let ts = now_ms();
        // Wrong key signature
        let bad_sig = make_signed_cmd(&rogue_key, "phone-1", "cmd-bad", RemoteAction::Ping, ts, ts + 10_000, "{}");
        assert_eq!(engine.handle_command(&bad_sig, "lan").error_code.as_deref(), Some("invalid_signature"));

        // Future clock skew
        let future = make_signed_cmd(&phone_key, "phone-1", "cmd-fut", RemoteAction::Ping, ts + 60_000, ts + 70_000, "{}");
        assert_eq!(engine.handle_command(&future, "lan").error_code.as_deref(), Some("clock_skew"));

        // Expired
        let expired = make_signed_cmd(&phone_key, "phone-1", "cmd-exp", RemoteAction::Ping, ts - 60_000, ts - 45_000, "{}");
        assert_eq!(engine.handle_command(&expired, "lan").error_code.as_deref(), Some("expired"));
    }

    #[test]
    fn persisted_replay_survives_restart() {
        let dir = std::env::temp_dir().join(format!("vr_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("remote.db");

        let phone_key = generate_p256_keypair();
        let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();
        let ts = now_ms();
        let cmd = make_signed_cmd(&phone_key, "phone-1", "persist-001", RemoteAction::Ping, ts, ts + 20_000, "{}");

        {
            let engine = CommandEngine::open(&db, "TestPC".into()).unwrap();
            let qr = engine.create_pairing_payload("127.0.0.1:18443", "fp");
            assert!(engine
                .complete_pairing(&PairRequest {
                    secret: qr.secret,
                    device_id: "phone-1".into(),
                    device_name: "Phone".into(),
                    device_pubkey_spki_b64: phone_pub,
                })
                .ok);
            assert!(engine.handle_command(&cmd, "lan").ok);
        }

        // Reopen DB from disk — replay cache must still reject persist-001
        {
            let engine2 = CommandEngine::open(&db, "TestPC".into()).unwrap();
            let ack = engine2.handle_command(&cmd, "lan");
            assert!(!ack.ok);
            assert_eq!(ack.error_code.as_deref(), Some("replayed_command"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stats_collects_without_nvml() {
        let stats = collect_stats(now_ms());
        assert!(stats.ram_total_mb > 0);
        assert!(stats.dgpu_status.contains("NVML skipped"));
    }

    #[test]
    fn launch_app_rejects_unapproved_and_ignores_injected_path() {
        let engine = CommandEngine::open_in_memory("TestPC".into()).unwrap();
        let phone_key = generate_p256_keypair();
        let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();
        let qr = engine.create_pairing_payload("127.0.0.1:18443", "fp");
        assert!(engine
            .complete_pairing(&PairRequest {
                secret: qr.secret,
                device_id: "phone-1".into(),
                device_name: "Phone".into(),
                device_pubkey_spki_b64: phone_pub,
            })
            .ok);

        let ts = now_ms();
        let cmd = make_signed_cmd(
            &phone_key,
            "phone-1",
            "launch-001",
            RemoteAction::LaunchApp,
            ts,
            ts + 15_000,
            r#"{"app_id":"evil-id","path":"C:\\Windows\\System32\\cmd.exe","args":"/c calc"}"#,
        );
        let ack = engine.handle_command(&cmd, "lan");
        assert!(!ack.ok);
        assert_eq!(ack.error_code.as_deref(), Some("app_not_allowlisted"));
    }

    #[test]
    fn media_key_and_volume_validate_payload() {
        let engine = CommandEngine::open_in_memory("TestPC".into()).unwrap();
        let phone_key = generate_p256_keypair();
        let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();
        let qr = engine.create_pairing_payload("127.0.0.1:18443", "fp");
        assert!(engine
            .complete_pairing(&PairRequest {
                secret: qr.secret,
                device_id: "phone-1".into(),
                device_name: "Phone".into(),
                device_pubkey_spki_b64: phone_pub,
            })
            .ok);

        let ts = now_ms();
        let bad_media = make_signed_cmd(
            &phone_key,
            "phone-1",
            "media-001",
            RemoteAction::MediaKey,
            ts,
            ts + 15_000,
            r#"{"key":"arbitrary_vk"}"#,
        );
        assert_eq!(
            engine.handle_command(&bad_media, "lan").error_code.as_deref(),
            Some("invalid_payload")
        );

        let bad_vol = make_signed_cmd(
            &phone_key,
            "phone-1",
            "vol-001",
            RemoteAction::SetVolume,
            ts,
            ts + 15_000,
            r#"{"level":"loud"}"#,
        );
        assert_eq!(
            engine.handle_command(&bad_vol, "lan").error_code.as_deref(),
            Some("invalid_payload")
        );
    }

    #[test]
    fn live_view_status_includes_full_control_notice() {
        let status = detect_live_view_status();
        assert!(status.security_notice.contains("full control"));
        assert!(!status.guidance.is_empty());
    }
}
