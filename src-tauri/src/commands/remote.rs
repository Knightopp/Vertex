use std::sync::{Arc, Mutex};
use tauri::{Manager, State};
use vertex_remote::{
    detect_live_view_status, now_ms, start_lan_server, AllowlistedApp, AuditLogEntry,
    CommandEngine, LiveViewStatus, PairedDevice, PairingPayload, TlsServerHandle, DEFAULT_LAN_PORT,
};

pub struct RemoteState {
    pub engine: Arc<CommandEngine>,
    pub server: Mutex<Option<TlsServerHandle>>,
}

impl RemoteState {
    pub fn init(app_handle: &tauri::AppHandle) -> Result<Self, String> {
        let app_dir = app_handle
            .path()
            .app_data_dir()
            .map_err(|e| format!("app_data_dir: {e}"))?;
        std::fs::create_dir_all(&app_dir).map_err(|e| format!("create app_data_dir: {e}"))?;

        let db_path = app_dir.join("vertex_remote.db");
        let pc_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Vertex PC".to_string());
        let engine = CommandEngine::open(&db_path, pc_name)?;

        // Disabled by default: only start the TLS server if user previously enabled it.
        let mut handle = None;
        if engine.is_enabled() {
            match start_lan_server(engine.clone(), DEFAULT_LAN_PORT) {
                Ok(h) => handle = Some(h),
                Err(e) => log::error!("[vertex-remote] failed to start on boot: {e}"),
            }
        }

        Ok(Self {
            engine,
            server: Mutex::new(handle),
        })
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    pub enabled: bool,
    pub running: bool,
    pub pc_id: String,
    pub pc_name: String,
    pub lan_addr: Option<String>,
    pub tls_cert_sha256: Option<String>,
    pub pc_signing_pubkey_spki_b64: String,
}

#[tauri::command]
pub fn remote_get_status(state: State<'_, RemoteState>) -> RemoteStatus {
    let guard = state.server.lock().unwrap();
    RemoteStatus {
        enabled: state.engine.is_enabled(),
        running: guard.is_some(),
        pc_id: state.engine.pc_id.clone(),
        pc_name: state.engine.pc_name.clone(),
        lan_addr: guard.as_ref().map(|h| h.lan_addr.clone()),
        tls_cert_sha256: guard.as_ref().map(|h| h.tls_cert_sha256.clone()),
        pc_signing_pubkey_spki_b64: state.engine.signing_pubkey_spki_b64.clone(),
    }
}

#[tauri::command]
pub fn remote_set_enabled(state: State<'_, RemoteState>, enabled: bool) -> Result<RemoteStatus, String> {
    state.engine.set_enabled(enabled)?;
    let mut guard = state.server.lock().unwrap();

    if enabled {
        if guard.is_none() {
            let h = start_lan_server(state.engine.clone(), DEFAULT_LAN_PORT)?;
            *guard = Some(h);
        }
    } else {
        if let Some(mut h) = guard.take() {
            h.stop();
        }
        state.engine.pairing.clear_session();
    }

    Ok(RemoteStatus {
        enabled: state.engine.is_enabled(),
        running: guard.is_some(),
        pc_id: state.engine.pc_id.clone(),
        pc_name: state.engine.pc_name.clone(),
        lan_addr: guard.as_ref().map(|h| h.lan_addr.clone()),
        tls_cert_sha256: guard.as_ref().map(|h| h.tls_cert_sha256.clone()),
        pc_signing_pubkey_spki_b64: state.engine.signing_pubkey_spki_b64.clone(),
    })
}

#[tauri::command]
pub fn remote_create_pairing(state: State<'_, RemoteState>) -> Result<PairingPayload, String> {
    let guard = state.server.lock().unwrap();
    let Some(h) = guard.as_ref() else {
        return Err("Enable Vertex Remote first before pairing a device.".to_string());
    };
    Ok(state
        .engine
        .create_pairing_payload(&h.lan_addr, &h.tls_cert_sha256))
}

#[tauri::command]
pub fn remote_list_devices(state: State<'_, RemoteState>) -> Vec<PairedDevice> {
    state.engine.list_devices()
}

#[tauri::command]
pub fn remote_revoke_device(state: State<'_, RemoteState>, device_id: String) -> Result<bool, String> {
    state.engine.revoke_device(&device_id)
}

#[tauri::command]
pub fn remote_list_audit(state: State<'_, RemoteState>, limit: Option<u32>) -> Vec<AuditLogEntry> {
    state.engine.list_audit(limit.unwrap_or(50).min(200))
}

#[tauri::command]
pub fn remote_list_allowlist(state: State<'_, RemoteState>) -> Vec<AllowlistedApp> {
    state.engine.list_allowlisted_apps()
}

#[tauri::command]
pub fn remote_approve_app(
    state: State<'_, RemoteState>,
    app_id: String,
    title: String,
    executable_path: String,
    pin_sha256: Option<bool>,
) -> Result<(), String> {
    let path = std::path::Path::new(&executable_path);
    if !path.exists() {
        return Err("Executable path does not exist on this PC.".to_string());
    }
    let sha256 = if pin_sha256.unwrap_or(true) {
        Some(vertex_remote::executors::file_sha256_hex(path)?)
    } else {
        None
    };
    state.engine.approve_app(AllowlistedApp {
        app_id,
        title,
        executable_path,
        sha256,
        approved_at_ms: now_ms(),
    })
}

#[tauri::command]
pub fn remote_remove_allowlist_app(state: State<'_, RemoteState>, app_id: String) -> Result<bool, String> {
    state.engine.remove_allowlisted_app(&app_id)
}

#[tauri::command]
pub fn remote_get_live_view_status() -> LiveViewStatus {
    detect_live_view_status()
}
