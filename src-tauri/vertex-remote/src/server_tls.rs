use crate::dpapi;
use crate::engine::CommandEngine;
use crate::protocol::{sha256_hex, CommandEnvelope, PairRequest};
use futures_util::{SinkExt, StreamExt};
use rcgen::generate_simple_self_signed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

const KV_TLS_CERT_DER: &str = "tls_cert_der";
const KV_TLS_KEY_DPAPI: &str = "tls_key_dpapi";
pub const DEFAULT_LAN_PORT: u16 = 18443;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireInbound {
    Pair { request: PairRequest },
    Command { envelope: CommandEnvelope },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireOutbound {
    PairResult { response: crate::protocol::PairResponse },
    Ack { envelope: crate::protocol::AckEnvelope },
    Error { message: String },
}

pub struct TlsServerHandle {
    pub lan_addr: String,
    pub tls_cert_sha256: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl TlsServerHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

pub fn local_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

fn load_or_create_tls_cert(engine: &CommandEngine) -> Result<(Vec<u8>, Vec<u8>, String), String> {
    let store = engine.store.lock().unwrap();
    let cert_opt = store.get_kv(KV_TLS_CERT_DER).map_err(|e| e.to_string())?;
    let key_opt = store.get_kv(KV_TLS_KEY_DPAPI).map_err(|e| e.to_string())?;

    if let (Some(cert_der), Some(key_blob)) = (cert_opt, key_opt) {
        let key_der = dpapi::unprotect_bytes(&key_blob)?;
        let fp = sha256_hex(&cert_der);
        return Ok((cert_der, key_der, fp));
    }

    let san = vec!["localhost".to_string(), "127.0.0.1".to_string(), local_lan_ip()];
    let certified = generate_simple_self_signed(san).map_err(|e| e.to_string())?;
    let cert_der = certified.cert.der().to_vec();
    let key_der = certified.key_pair.serialize_der();
    let key_blob = dpapi::protect_bytes(&key_der)?;

    store
        .set_kv(KV_TLS_CERT_DER, &cert_der)
        .map_err(|e| e.to_string())?;
    store
        .set_kv(KV_TLS_KEY_DPAPI, &key_blob)
        .map_err(|e| e.to_string())?;

    let fp = sha256_hex(&cert_der);
    Ok((cert_der, key_der, fp))
}

/// Starts the LAN TLS WebSocket server on a background Tokio task (only called when enabled).
pub fn start_lan_server(
    engine: Arc<CommandEngine>,
    port: u16,
) -> Result<TlsServerHandle, String> {
    let (cert_der, key_der, tls_cert_sha256) = load_or_create_tls_cert(&engine)?;
    // Use `ring` explicitly to avoid requiring cmake/nasm for aws-lc-sys on Windows.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let _ = rustls::crypto::CryptoProvider::install_default((*provider).clone());

    let cert_chain = vec![CertificateDer::from(cert_der)];
    let private_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der));

    let tls_config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS protocol version error: {e}"))?
        .with_no_client_auth()
        .with_single_cert(cert_chain, private_key)
        .map_err(|e| format!("TLS config error: {e}"))?;

    let acceptor = TlsAcceptor::from(Arc::new(tls_config));
    let bind_addr: SocketAddr = format!("0.0.0.0:{port}")
        .parse()
        .map_err(|e| format!("Invalid bind addr: {e}"))?;
    let lan_addr = format!("{}:{}", local_lan_ip(), port);
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    std::thread::Builder::new()
        .name("vertex-remote-tls".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    log::error!("[vertex-remote] tokio runtime error: {e}");
                    return;
                }
            };

            rt.block_on(async move {
                let listener = match TcpListener::bind(bind_addr).await {
                    Ok(l) => l,
                    Err(e) => {
                        log::error!("[vertex-remote] bind {bind_addr} failed: {e}");
                        return;
                    }
                };
                log::info!("[vertex-remote] LAN TLS WebSocket listening on {bind_addr}");

                loop {
                    tokio::select! {
                        _ = &mut shutdown_rx => {
                            log::info!("[vertex-remote] LAN TLS server stopping");
                            break;
                        }
                        accepted = listener.accept() => {
                            let Ok((tcp, _peer)) = accepted else { continue; };
                            let acc = acceptor.clone();
                            let eng = engine.clone();
                            tokio::spawn(async move {
                                let Ok(tls) = acc.accept(tcp).await else { return; };
                                let Ok(ws) = accept_async(tls).await else { return; };
                                handle_ws(ws, eng).await;
                            });
                        }
                    }
                }
            });
        })
        .map_err(|e| format!("spawn TLS thread failed: {e}"))?;

    Ok(TlsServerHandle {
        lan_addr,
        tls_cert_sha256,
        shutdown_tx: Some(shutdown_tx),
    })
}

async fn handle_ws<S>(ws: tokio_tungstenite::WebSocketStream<S>, engine: Arc<CommandEngine>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut write, mut read) = ws.split();
    while let Some(Ok(msg)) = read.next().await {
        let Message::Text(text) = msg else { continue; };
        let outbound = match serde_json::from_str::<WireInbound>(&text) {
            Ok(WireInbound::Pair { request }) => {
                let response = engine.complete_pairing(&request);
                WireOutbound::PairResult { response }
            }
            Ok(WireInbound::Command { envelope }) => {
                let ack = engine.handle_command(&envelope, "lan");
                WireOutbound::Ack { envelope: ack }
            }
            Err(e) => WireOutbound::Error {
                message: format!("invalid message: {e}"),
            },
        };
        if let Ok(json) = serde_json::to_string(&outbound) {
            if write.send(Message::Text(json.into())).await.is_err() {
                break;
            }
        }
    }
}
