//! Phase 4: Sunshine / Moonlight + Tailscale detection & status helper.
//! Vertex does NOT capture the screen, implement WebRTC, or bundle/copy Sunshine or Moonlight code.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveViewStatus {
    pub sunshine_installed: bool,
    pub sunshine_path: Option<String>,
    pub tailscale_installed: bool,
    pub tailscale_path: Option<String>,
    pub security_notice: String,
    pub guidance: String,
}

/// Checks local installation status of Sunshine and Tailscale without spawning background processes.
pub fn detect_live_view_status() -> LiveViewStatus {
    let sunshine_candidates = [
        r"C:\Program Files\Sunshine\sunshine.exe",
        r"C:\Program Files (x86)\Sunshine\sunshine.exe",
    ];
    let sunshine_path = sunshine_candidates
        .iter()
        .find(|p| Path::new(p).exists())
        .map(|s| (*s).to_string());

    let tailscale_candidates = [
        r"C:\Program Files\Tailscale\tailscale.exe",
        r"C:\Program Files (x86)\Tailscale\tailscale.exe",
    ];
    let tailscale_path = tailscale_candidates
        .iter()
        .find(|p| Path::new(p).exists())
        .map(|s| (*s).to_string());

    let sunshine_installed = sunshine_path.is_some();
    let tailscale_installed = tailscale_path.is_some();

    let guidance = match (sunshine_installed, tailscale_installed) {
        (true, true) => {
            "Ready: open Moonlight on your phone for LAN Live View, or connect via Tailscale when away from home."
        }
        (true, false) => {
            "Sunshine is installed for LAN Live View. Install Tailscale on PC + phone to use Live View away from home."
        }
        (false, true) => {
            "Install Sunshine (as a Windows service for lock screen / UAC capture) to enable Live View."
        }
        (false, false) => {
            "Install Sunshine (Windows service) + Tailscale on PC, and Moonlight + Tailscale on your phone."
        }
    }
    .to_string();

    LiveViewStatus {
        sunshine_installed,
        sunshine_path,
        tailscale_installed,
        tailscale_path,
        security_notice: "Remote input via Moonlight counts as full control of this PC.".to_string(),
        guidance,
    }
}
