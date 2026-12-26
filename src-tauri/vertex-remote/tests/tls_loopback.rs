use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use std::sync::{Arc, Mutex};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::client_async;
use tokio_tungstenite::tungstenite::Message;
use vertex_remote::crypto::{export_public_key_spki_b64, generate_p256_keypair, sign_der_b64, verify_der_b64};
use vertex_remote::protocol::{ack_signing_bytes, command_signing_bytes, sha256_hex};
use vertex_remote::{now_ms, start_lan_server, CommandEngine, CommandEnvelope, PairRequest, RemoteAction, PROTOCOL_VERSION};

#[derive(Debug)]
struct PinnedCertVerifier {
    expected_sha256_hex: String,
    saw_mismatch: Arc<Mutex<bool>>,
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let actual = sha256_hex(end_entity.as_ref());
        if actual.eq_ignore_ascii_case(&self.expected_sha256_hex) {
            Ok(ServerCertVerified::assertion())
        } else {
            *self.saw_mismatch.lock().unwrap() = true;
            Err(TlsError::General("TLS pin mismatch".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        #[allow(deprecated)]
        let algs = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, &algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        #[allow(deprecated)]
        let algs = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, &algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        #[allow(deprecated)]
        let algs = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        algs.supported_schemes()
    }
}

#[tokio::test]
async fn tls_websocket_pinning_pair_and_signed_ping() {
    let engine = CommandEngine::open_in_memory("LoopbackPC".into()).unwrap();
    let port = 18457;
    let mut handle = start_lan_server(engine.clone(), port).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    // 1. Wrong pin MUST fail TLS handshake
    let saw_mismatch = Arc::new(Mutex::new(false));
    let bad_cfg = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedCertVerifier {
            expected_sha256_hex: "00".repeat(32),
            saw_mismatch: saw_mismatch.clone(),
        }))
        .with_no_client_auth();
    let tcp_bad = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let sni = ServerName::try_from("localhost").unwrap();
    let bad_tls = TlsConnector::from(Arc::new(bad_cfg)).connect(sni.clone(), tcp_bad).await;
    assert!(bad_tls.is_err());
    assert!(*saw_mismatch.lock().unwrap());

    // 2. Correct pin succeeds, pairs, executes signed ping, verifies PC ack signature
    let good_cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedCertVerifier {
            expected_sha256_hex: handle.tls_cert_sha256.clone(),
            saw_mismatch: Arc::new(Mutex::new(false)),
        }))
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let tls = TlsConnector::from(Arc::new(good_cfg)).connect(sni, tcp).await.unwrap();
    let (mut ws, _) = client_async("wss://localhost:18457/", tls).await.unwrap();

    let qr = engine.create_pairing_payload(&handle.lan_addr, &handle.tls_cert_sha256);
    let phone_key = generate_p256_keypair();
    let phone_pub = export_public_key_spki_b64(phone_key.verifying_key()).unwrap();

    let pair_wire = serde_json::json!({
        "type": "pair",
        "request": PairRequest {
            secret: qr.secret,
            device_id: "tls-phone-1".into(),
            device_name: "Loopback Phone".into(),
            device_pubkey_spki_b64: phone_pub,
        }
    });
    ws.send(Message::Text(pair_wire.to_string().into())).await.unwrap();
    let pair_reply = ws.next().await.unwrap().unwrap().into_text().unwrap();
    let pair_json: serde_json::Value = serde_json::from_str(&pair_reply).unwrap();
    assert_eq!(pair_json["response"]["ok"], true);

    let ts = now_ms();
    let mut cmd = CommandEnvelope {
        cmd_id: "tls-cmd-1".into(),
        protocol_version: PROTOCOL_VERSION,
        device_id: "tls-phone-1".into(),
        issued_at_ms: ts,
        expires_at_ms: ts + 15_000,
        action: RemoteAction::Ping,
        payload_json: "{}".into(),
        signature: String::new(),
    };
    cmd.signature = sign_der_b64(&phone_key, &command_signing_bytes(&cmd));
    let cmd_wire = serde_json::json!({ "type": "command", "envelope": cmd });
    ws.send(Message::Text(cmd_wire.to_string().into())).await.unwrap();

    let ack_reply = ws.next().await.unwrap().unwrap().into_text().unwrap();
    let ack_json: serde_json::Value = serde_json::from_str(&ack_reply).unwrap();
    let env = &ack_json["envelope"];
    assert_eq!(env["ok"], true);

    // Verify PC's ECDSA P-256 signature on the ack!
    let ack_bytes = ack_signing_bytes(
        env["cmd_id"].as_str().unwrap(),
        env["protocol_version"].as_u64().unwrap() as u32,
        env["pc_id"].as_str().unwrap(),
        env["issued_at_ms"].as_i64().unwrap(),
        env["ok"].as_bool().unwrap(),
        env["error_code"].as_str(),
        env["data_json"].as_str().unwrap(),
    );
    assert!(verify_der_b64(
        &qr.pc_signing_pubkey_spki_b64,
        &ack_bytes,
        env["signature"].as_str().unwrap()
    )
    .is_ok());

    let _ = ws.close(None).await;
    handle.stop();
}
