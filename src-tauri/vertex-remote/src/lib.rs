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
pub mod supabase_relay;

pub use engine::{now_ms, CommandEngine};
pub use live_view::{detect_live_view_status, LiveViewStatus};
pub use pairing::{PendingPairingRequest, ShortCodePairingSession};
pub use protocol::{
    AckEnvelope, CommandEnvelope, DevicePermissions, PairRequest, PairResponse, PairingPayload,
    RemoteAction, StatsPayload, PROTOCOL_VERSION,
};
pub use server_tls::{start_lan_server, TlsServerHandle, DEFAULT_LAN_PORT};
pub use store::{AllowlistedApp, AuditLogEntry, PairedDevice, RemoteStore};
pub use supabase_relay::{
    clear_config as clear_supabase_config, load_config as load_supabase_config,
    save_config as save_supabase_config, start_supabase_relay, SupabaseRelayConfig,
    SupabaseRelayHandle, SupabaseRelayStatus,
};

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

    #[test]
    fn rate_limit_blocks_command_flood() {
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
        // RATE_LIMIT_MAX_CMDS is 20 per 10s window
        for i in 0..20 {
            let cmd = make_signed_cmd(
                &phone_key,
                "phone-1",
                &format!("flood-{i}"),
                RemoteAction::Ping,
                ts,
                ts + 15_000,
                "{}",
            );
            assert!(engine.handle_command(&cmd, "lan").ok, "cmd {i} should pass");
        }
        let over = make_signed_cmd(
            &phone_key,
            "phone-1",
            "flood-20",
            RemoteAction::Ping,
            ts,
            ts + 15_000,
            "{}",
        );
        let ack = engine.handle_command(&over, "lan");
        assert!(!ack.ok);
        assert_eq!(ack.error_code.as_deref(), Some("rate_limited"));
    }

    #[test]
    fn permission_checks_and_protocol_version_enforced() {
        let engine = CommandEngine::open_in_memory("TestPC".into()).unwrap();
        let phone_key = generate_p256_keypair();
        let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();

        let ts = now_ms();
        // Directly insert a restricted device (stats only, no power/media/launch)
        engine
            .store
            .lock()
            .unwrap()
            .upsert_device(&PairedDevice {
                device_id: "restricted".into(),
                device_name: "Restricted".into(),
                pubkey_spki_b64: phone_pub,
                permissions: DevicePermissions {
                    allow_stats: true,
                    allow_power: false,
                    allow_media: false,
                    allow_launch: false,
                },
                paired_at_ms: ts,
                last_seen_ms: None,
                revoked_at_ms: None,
            })
            .unwrap();

        // Unknown device rejected
        let unknown = make_signed_cmd(&phone_key, "nope", "u-1", RemoteAction::Ping, ts, ts + 10_000, "{}");
        assert_eq!(engine.handle_command(&unknown, "lan").error_code.as_deref(), Some("unknown_device"));

        // Bad protocol version rejected
        let mut bad_ver = make_signed_cmd(&phone_key, "restricted", "v-1", RemoteAction::Ping, ts, ts + 10_000, "{}");
        bad_ver.protocol_version = 99;
        assert_eq!(engine.handle_command(&bad_ver, "lan").error_code.as_deref(), Some("bad_protocol_version"));

        // Power, media, and launch denied
        let lock_cmd = make_signed_cmd(&phone_key, "restricted", "p-1", RemoteAction::Lock, ts, ts + 10_000, "{}");
        assert_eq!(engine.handle_command(&lock_cmd, "lan").error_code.as_deref(), Some("permission_denied"));

        let mute_cmd = make_signed_cmd(&phone_key, "restricted", "m-1", RemoteAction::ToggleMute, ts, ts + 10_000, "{}");
        assert_eq!(engine.handle_command(&mute_cmd, "lan").error_code.as_deref(), Some("permission_denied"));

        let launch_cmd = make_signed_cmd(
            &phone_key,
            "restricted",
            "l-1",
            RemoteAction::LaunchApp,
            ts,
            ts + 10_000,
            r#"{"app_id":"abc"}"#,
        );
        assert_eq!(engine.handle_command(&launch_cmd, "lan").error_code.as_deref(), Some("permission_denied"));
    }

    #[test]
    fn allowlisted_app_rejects_sha256_mismatch_and_missing_file() {
        let missing = AllowlistedApp {
            app_id: "m1".into(),
            title: "Missing".into(),
            executable_path: r"C:\definitely_missing_vertex_test_binary.exe".into(),
            sha256: None,
            approved_at_ms: now_ms(),
        };
        assert!(executors::launch_allowlisted_app(&missing)
            .unwrap_err()
            .contains("no longer exists"));

        let temp_file = std::env::temp_dir().join(format!("vr_hash_test_{}.bin", uuid::Uuid::new_v4()));
        std::fs::write(&temp_file, b"trusted-content").unwrap();
        let actual_hash = executors::file_sha256_hex(&temp_file).unwrap();
        assert_eq!(actual_hash.len(), 64);

        // Tamper the file after approval
        std::fs::write(&temp_file, b"tampered-content").unwrap();
        let tampered = AllowlistedApp {
            app_id: "t1".into(),
            title: "Tampered".into(),
            executable_path: temp_file.to_string_lossy().to_string(),
            sha256: Some(actual_hash),
            approved_at_ms: now_ms(),
        };
        let err = executors::launch_allowlisted_app(&tampered).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"));
        let _ = std::fs::remove_file(&temp_file);
    }

    #[test]
    fn canonical_signing_vectors_match_kotlin_protocol_test() {
        let cmd = CommandEnvelope {
            cmd_id: "cmd-1".into(),
            protocol_version: 1,
            device_id: "phone-1".into(),
            issued_at_ms: 1000,
            expires_at_ms: 16000,
            action: RemoteAction::Lock,
            payload_json: "{}".into(),
            signature: String::new(),
        };
        let cmd_bytes = command_signing_bytes(&cmd);
        let expected_hash = protocol::sha256_hex(b"{}");
        assert_eq!(
            String::from_utf8(cmd_bytes).unwrap(),
            format!("v1|cmd|cmd-1|1|phone-1|1000|16000|lock|{expected_hash}")
        );

        let ack_bytes = ack_signing_bytes("cmd-1", 1, "pc-1", 2000, true, None, r#"{"ok":true}"#);
        let expected_ack_hash = protocol::sha256_hex(br#"{"ok":true}"#);
        assert_eq!(
            String::from_utf8(ack_bytes).unwrap(),
            format!("v1|ack|cmd-1|1|pc-1|2000|true||{expected_ack_hash}")
        );
    }

    #[test]
    fn supabase_relay_config_roundtrip_and_clear() {
        let engine = CommandEngine::open_in_memory("TestPC".into()).unwrap();
        assert!(load_supabase_config(&engine).is_none());

        let cfg = SupabaseRelayConfig {
            url: "https://example.supabase.co".into(),
            anon_key: "anon-public-key".into(),
            owner_uid: "user-123".into(),
        };
        save_supabase_config(&engine, &cfg, "refresh-secret-token").unwrap();

        let (loaded, rt) = load_supabase_config(&engine).unwrap();
        assert_eq!(loaded.url, cfg.url);
        assert_eq!(loaded.owner_uid, "user-123");
        assert_eq!(rt, "refresh-secret-token");
        assert_eq!(
            supabase_relay::topic_for(&loaded.owner_uid, &engine.pc_id),
            format!("remote:pc:user-123:{}", engine.pc_id)
        );

        clear_supabase_config(&engine).unwrap();
        assert!(load_supabase_config(&engine).is_none());
    }

    #[test]
    fn short_code_pin_pairing_sas_lockout_and_approval() {
        let engine = CommandEngine::open_in_memory("TestPC".into()).unwrap();
        assert!(engine.pc_code.starts_with("VTX-"));
        assert_eq!(engine.pc_code.len(), 13); // VTX-XXXX-XXXX

        let phone_key = generate_p256_keypair();
        let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();
        let sess = engine.create_pin_pairing();
        assert_eq!(sess.pin.len(), 6);

        // Wrong PIN fails and decrements attempts
        assert_eq!(
            engine
                .submit_pin_pairing("certfp", "000000", "d1", "Phone", &phone_pub, "supabase")
                .unwrap_err(),
            "invalid_pairing_pin"
        );

        // Right PIN creates pending approval with deterministic 6-digit SAS code
        let pending = engine
            .submit_pin_pairing("certfp", &sess.pin, "d1", "Phone", &phone_pub, "supabase")
            .unwrap();
        assert_eq!(pending.sas_code.len(), 6);
        assert_eq!(engine.list_pending_pairings().len(), 1);

        // Approve on PC permanently pairs device & consumes PIN
        let paired = engine.approve_pending_pairing("d1").unwrap();
        assert_eq!(paired.device_id, "d1");
        assert!(engine.active_pin_pairing().is_none());
        assert!(engine.list_pending_pairings().is_empty());

        // Lockout after 5 failed guesses
        let _sess2 = engine.create_pin_pairing();
        for _ in 0..4 {
            assert_eq!(
                engine
                    .submit_pin_pairing("certfp", "999999", "d2", "Evil", &phone_pub, "lan")
                    .unwrap_err(),
                "invalid_pairing_pin"
            );
        }
        assert_eq!(
            engine
                .submit_pin_pairing("certfp", "999999", "d2", "Evil", &phone_pub, "lan")
                .unwrap_err(),
            "pairing_pin_locked_out"
        );
        assert!(engine.active_pin_pairing().is_none());
    }
}
