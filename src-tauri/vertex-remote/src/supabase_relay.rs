//! PC-side Supabase Realtime Broadcast relay (untrusted transport).
//!
//! Runs autonomously inside `vertex-remote` even when the main Vertex window is hidden/closed to tray:
//! - Refresh token is stored DPAPI-protected in `RemoteStore` KV (never service-role key).
//! - Refreshes short-lived JWT access tokens over TLS (HTTP/1.1 POST to `/auth/v1/token`) before expiry.
//! - Joins private Broadcast channel `remote:pc:<owner_uid>:<pc_id>` over WSS (`tokio-rustls` + `webpki-roots`).
//! - Feeds every incoming `cmd` into `CommandEngine::handle_command(&cmd, "supabase")` so all
//!   ECDSA P-256 signature, replay, TTL, clock-skew, revocation, rate-limit, and permission checks apply identically.
//! - Sends back PC-signed `ack` Broadcasts.
//! - Reconnects with bounded exponential backoff after sleep/wake or network drops.

use crate::dpapi;
use crate::engine::CommandEngine;
use crate::protocol::CommandEnvelope;
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::client_async;
use tokio_tungstenite::tungstenite::Message;

const KV_SUPA_CONFIG: &str = "supabase_relay_config";
const KV_SUPA_REFRESH_DPAPI: &str = "supabase_refresh_token_dpapi";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupabaseRelayConfig {
    pub url: String,
    pub anon_key: String,
    pub owner_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupabaseRelayStatus {
    pub configured: bool,
    pub running: bool,
    pub connected: bool,
    pub owner_uid: Option<String>,
    pub topic: Option<String>,
    pub last_error: Option<String>,
}

struct RelaySharedState {
    connected: bool,
    last_error: Option<String>,
}

pub struct SupabaseRelayHandle {
    pub owner_uid: String,
    pub topic: String,
    shared: Arc<Mutex<RelaySharedState>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl SupabaseRelayHandle {
    pub fn status(&self, configured: bool) -> SupabaseRelayStatus {
        let s = self.shared.lock().unwrap();
        SupabaseRelayStatus {
            configured,
            running: self.shutdown_tx.is_some(),
            connected: s.connected,
            owner_uid: Some(self.owner_uid.clone()),
            topic: Some(self.topic.clone()),
            last_error: s.last_error.clone(),
        }
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.shared.lock().unwrap().connected = false;
    }
}

pub fn topic_for(owner_uid: &str, pc_id: &str) -> String {
    format!("remote:pc:{owner_uid}:{pc_id}")
}

/// Persists Supabase relay config + DPAPI-encrypted refresh token.
pub fn save_config(
    engine: &CommandEngine,
    config: &SupabaseRelayConfig,
    refresh_token: &str,
) -> Result<(), String> {
    let cfg_bytes = serde_json::to_vec(config).map_err(|e| format!("serialize config: {e}"))?;
    let rt_blob = dpapi::protect_bytes(refresh_token.as_bytes())?;
    let store = engine.store.lock().unwrap();
    store.set_kv(KV_SUPA_CONFIG, &cfg_bytes).map_err(|e| e.to_string())?;
    store
        .set_kv(KV_SUPA_REFRESH_DPAPI, &rt_blob)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_config(engine: &CommandEngine) -> Option<(SupabaseRelayConfig, String)> {
    let (cfg_bytes, rt_blob) = {
        let store = engine.store.lock().unwrap();
        let c = store.get_kv(KV_SUPA_CONFIG).ok()??;
        let r = store.get_kv(KV_SUPA_REFRESH_DPAPI).ok()??;
        (c, r)
    };
    let config: SupabaseRelayConfig = serde_json::from_slice(&cfg_bytes).ok()?;
    let rt_bytes = dpapi::unprotect_bytes(&rt_blob).ok()?;
    let refresh_token = String::from_utf8(rt_bytes).ok()?;
    if config.url.is_empty() || config.anon_key.is_empty() || config.owner_uid.is_empty() || refresh_token.is_empty() {
        return None;
    }
    Some((config, refresh_token))
}

pub fn clear_config(engine: &CommandEngine) -> Result<(), String> {
    let store = engine.store.lock().unwrap();
    store.set_kv(KV_SUPA_CONFIG, b"").map_err(|e| e.to_string())?;
    store
        .set_kv(KV_SUPA_REFRESH_DPAPI, b"")
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn parse_https_host(url: &str) -> Result<String, String> {
    let trimmed = url.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or_else(|| "Supabase URL must start with https://".to_string())?;
    let host = rest.split('/').next().unwrap_or("").trim();
    if host.is_empty() {
        return Err("Invalid Supabase host".to_string());
    }
    Ok(host.to_string())
}

fn build_tls_connector() -> Result<TlsConnector, String> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS protocol error: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

struct RefreshedSession {
    access_token: String,
    refresh_token: String,
    expires_in_secs: u64,
}

/// Refreshes a Supabase Auth session over raw TLS HTTP/1.1 without pulling in `reqwest`.
async fn refresh_access_token(
    connector: &TlsConnector,
    host: &str,
    anon_key: &str,
    refresh_token: &str,
) -> Result<RefreshedSession, String> {
    let body = serde_json::json!({ "refresh_token": refresh_token }).to_string();
    let req = format!(
        "POST /auth/v1/token?grant_type=refresh_token HTTP/1.1\r\n\
         Host: {host}\r\n\
         apikey: {anon_key}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );

    let tcp = tokio::time::timeout(Duration::from_secs(8), TcpStream::connect((host, 443)))
        .await
        .map_err(|_| "Auth connect timeout".to_string())?
        .map_err(|e| format!("Auth TCP error: {e}"))?;
    let sni = ServerName::try_from(host.to_string())
        .map_err(|e| format!("Invalid SNI host: {e}"))?;
    let mut tls = tokio::time::timeout(Duration::from_secs(8), connector.connect(sni, tcp))
        .await
        .map_err(|_| "Auth TLS timeout".to_string())?
        .map_err(|e| format!("Auth TLS error: {e}"))?;

    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| format!("Auth write error: {e}"))?;
    tls.flush().await.ok();

    let mut raw = Vec::with_capacity(4096);
    let _ = tokio::time::timeout(Duration::from_secs(8), tls.read_to_end(&mut raw))
        .await
        .map_err(|_| "Auth read timeout".to_string())?;
    let text = String::from_utf8_lossy(&raw);
    let (headers, resp_body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "Malformed HTTP response from Supabase Auth".to_string())?;
    let status_line = headers.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") {
        return Err(format!("Auth refresh rejected: {status_line}"));
    }

    let val: serde_json::Value =
        serde_json::from_str(resp_body.trim()).map_err(|e| format!("Auth JSON error: {e}"))?;
    let access_token = val["access_token"]
        .as_str()
        .ok_or_else(|| "Missing access_token".to_string())?
        .to_string();
    let new_refresh = val["refresh_token"]
        .as_str()
        .unwrap_or(refresh_token)
        .to_string();
    let expires_in = val["expires_in"].as_u64().unwrap_or(3600);

    Ok(RefreshedSession {
        access_token,
        refresh_token: new_refresh,
        expires_in_secs: expires_in,
    })
}

/// Starts the background Supabase Realtime Broadcast listener (only when enabled & configured).
pub fn start_supabase_relay(
    engine: Arc<CommandEngine>,
    config: SupabaseRelayConfig,
    initial_refresh_token: String,
    initial_access_token: Option<String>,
) -> Result<SupabaseRelayHandle, String> {
    let host = parse_https_host(&config.url)?;
    let connector = build_tls_connector()?;
    let topic = topic_for(&config.owner_uid, &engine.pc_id);
    let rt_topic = format!("realtime:{topic}");
    let shared = Arc::new(Mutex::new(RelaySharedState {
        connected: false,
        last_error: None,
    }));
    let shared_bg = shared.clone();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let owner_uid = config.owner_uid.clone();
    let topic_ret = topic.clone();

    std::thread::Builder::new()
        .name("vertex-remote-supabase".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    shared_bg.lock().unwrap().last_error = Some(format!("runtime error: {e}"));
                    return;
                }
            };

            rt.block_on(async move {
                let mut current_refresh = initial_refresh_token;
                let mut cached_access = initial_access_token;
                let mut backoff_secs = 2u64;

                loop {
                    // Refresh access token if needed
                    let access_token = match cached_access.take() {
                        Some(tok) if !tok.is_empty() => tok,
                        _ => match refresh_access_token(&connector, &host, &config.anon_key, &current_refresh).await {
                            Ok(sess) => {
                                if sess.refresh_token != current_refresh {
                                    current_refresh = sess.refresh_token.clone();
                                    let _ = save_config(&engine, &config, &current_refresh);
                                }
                                log::info!(
                                    "[vertex-remote] Supabase token refreshed (expires_in={}s)",
                                    sess.expires_in_secs
                                );
                                sess.access_token
                            }
                            Err(e) => {
                                let mut s = shared_bg.lock().unwrap();
                                s.connected = false;
                                s.last_error = Some(e);
                                drop(s);
                                tokio::select! {
                                    _ = &mut shutdown_rx => break,
                                    _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                                }
                                backoff_secs = (backoff_secs * 2).min(60);
                                continue;
                            }
                        },
                    };

                    let conn_res = run_realtime_session(
                        &connector,
                        &host,
                        &config.anon_key,
                        &rt_topic,
                        &access_token,
                        &engine,
                        &shared_bg,
                        &mut shutdown_rx,
                    )
                    .await;

                    shared_bg.lock().unwrap().connected = false;
                    match conn_res {
                        SessionOutcome::Shutdown => break,
                        SessionOutcome::Disconnected(err) => {
                            if let Some(msg) = err {
                                shared_bg.lock().unwrap().last_error = Some(msg);
                            } else {
                                backoff_secs = 2;
                            }
                            tokio::select! {
                                _ = &mut shutdown_rx => break,
                                _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                            }
                            backoff_secs = (backoff_secs * 2).min(60);
                        }
                    }
                }
            });
        })
        .map_err(|e| format!("spawn supabase relay failed: {e}"))?;

    Ok(SupabaseRelayHandle {
        owner_uid,
        topic: topic_ret,
        shared,
        shutdown_tx: Some(shutdown_tx),
    })
}

enum SessionOutcome {
    Shutdown,
    Disconnected(Option<String>),
}

#[allow(clippy::too_many_arguments)]
async fn run_realtime_session(
    connector: &TlsConnector,
    host: &str,
    anon_key: &str,
    rt_topic: &str,
    access_token: &str,
    engine: &Arc<CommandEngine>,
    shared: &Arc<Mutex<RelaySharedState>>,
    shutdown_rx: &mut oneshot::Receiver<()>,
) -> SessionOutcome {
    let tcp = match tokio::time::timeout(Duration::from_secs(8), TcpStream::connect((host, 443))).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return SessionOutcome::Disconnected(Some(format!("TCP connect: {e}"))),
        Err(_) => return SessionOutcome::Disconnected(Some("TCP connect timeout".to_string())),
    };
    let sni = match ServerName::try_from(host.to_string()) {
        Ok(s) => s,
        Err(e) => return SessionOutcome::Disconnected(Some(format!("SNI: {e}"))),
    };
    let tls = match tokio::time::timeout(Duration::from_secs(8), connector.connect(sni, tcp)).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return SessionOutcome::Disconnected(Some(format!("TLS handshake: {e}"))),
        Err(_) => return SessionOutcome::Disconnected(Some("TLS handshake timeout".to_string())),
    };

    let ws_url = format!("wss://{host}/realtime/v1/websocket?apikey={anon_key}&vsn=1.0.0");
    let (mut ws, _) = match client_async(&ws_url, tls).await {
        Ok(pair) => pair,
        Err(e) => return SessionOutcome::Disconnected(Some(format!("WS upgrade: {e}"))),
    };

    let mut ref_counter = 1u64;
    let mut next_ref = || {
        let r = ref_counter.to_string();
        ref_counter += 1;
        r
    };

    let join_msg = serde_json::json!({
        "topic": rt_topic,
        "event": "phx_join",
        "payload": {
            "config": {
                "broadcast": { "ack": true, "self": false },
                "presence": { "key": "" },
                "private": true
            },
            "access_token": access_token
        },
        "ref": next_ref(),
    });
    if let Err(e) = ws.send(Message::Text(join_msg.to_string().into())).await {
        return SessionOutcome::Disconnected(Some(format!("join send: {e}")));
    }

    let mut heartbeat = tokio::time::interval(Duration::from_secs(25));
    heartbeat.tick().await; // consume initial immediate tick

    loop {
        tokio::select! {
            _ = &mut *shutdown_rx => {
                let _ = ws.close(None).await;
                return SessionOutcome::Shutdown;
            }
            _ = heartbeat.tick() => {
                let hb = serde_json::json!({
                    "topic": "phoenix",
                    "event": "heartbeat",
                    "payload": {},
                    "ref": next_ref(),
                });
                if ws.send(Message::Text(hb.to_string().into())).await.is_err() {
                    return SessionOutcome::Disconnected(Some("heartbeat failed".to_string()));
                }
            }
            incoming = ws.next() => {
                let Some(Ok(msg)) = incoming else {
                    return SessionOutcome::Disconnected(Some("stream closed".to_string()));
                };
                let Message::Text(text) = msg else { continue; };
                let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else { continue; };

                if val.get("event").and_then(|e| e.as_str()) == Some("phx_reply")
                    && val.get("topic").and_then(|t| t.as_str()) == Some(rt_topic)
                {
                    let status = val["payload"]["status"].as_str().unwrap_or("");
                    if status == "ok" {
                        let mut s = shared.lock().unwrap();
                        s.connected = true;
                        s.last_error = None;
                    } else {
                        let reason = val["payload"]["response"].to_string();
                        return SessionOutcome::Disconnected(Some(format!("channel join {status}: {reason}")));
                    }
                    continue;
                }

                if val.get("event").and_then(|e| e.as_str()) == Some("broadcast")
                    && val["payload"]["event"].as_str() == Some("pair_pin")
                {
                    let req = &val["payload"]["payload"];
                    let pin = req["pin"].as_str().unwrap_or("");
                    let device_id = req["device_id"].as_str().unwrap_or("");
                    let device_name = req["device_name"].as_str().unwrap_or("Vertex Phone");
                    let device_pubkey = req["device_pubkey_spki_b64"].as_str().unwrap_or("");
                    let cert_fp = req["tls_cert_sha256"].as_str().unwrap_or("");
                    let reply_payload = match engine.submit_pin_pairing(
                        cert_fp,
                        pin,
                        device_id,
                        device_name,
                        device_pubkey,
                        "supabase",
                    ) {
                        Ok(pending) => serde_json::json!({
                            "device_id": pending.device_id,
                            "status": "pending_approval",
                            "sas_code": pending.sas_code,
                        }),
                        Err(err) => serde_json::json!({
                            "device_id": device_id,
                            "status": "rejected",
                            "error": err,
                        }),
                    };
                    let reply = serde_json::json!({
                        "topic": rt_topic,
                        "event": "broadcast",
                        "payload": {
                            "type": "broadcast",
                            "event": "pair_status",
                            "payload": reply_payload,
                        },
                        "ref": next_ref(),
                    });
                    let _ = ws.send(Message::Text(reply.to_string().into())).await;
                    continue;
                }

                if val.get("event").and_then(|e| e.as_str()) == Some("broadcast")
                    && val["payload"]["event"].as_str() == Some("cmd")
                {
                    let cmd_val = val["payload"]["payload"].clone();
                    let Ok(cmd) = serde_json::from_value::<CommandEnvelope>(cmd_val) else {
                        continue;
                    };
                    let ack = engine.handle_command(&cmd, "supabase");
                    let reply = serde_json::json!({
                        "topic": rt_topic,
                        "event": "broadcast",
                        "payload": {
                            "type": "broadcast",
                            "event": "ack",
                            "payload": ack,
                        },
                        "ref": next_ref(),
                    });
                    if ws.send(Message::Text(reply.to_string().into())).await.is_err() {
                        return SessionOutcome::Disconnected(Some("ack send failed".to_string()));
                    }
                }
            }
        }
    }
}
