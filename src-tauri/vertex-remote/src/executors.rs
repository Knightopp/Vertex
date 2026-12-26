//! OS-level allowlisted command executors for Vertex Remote.
//! No shell execution, no arbitrary paths, no forced shutdowns (`/f`).

use crate::store::AllowlistedApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKeyAction {
    PlayPause,
    Next,
    Prev,
    Stop,
}

impl MediaKeyAction {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_lowercase().as_str() {
            "play_pause" => Ok(Self::PlayPause),
            "next" => Ok(Self::Next),
            "prev" | "previous" => Ok(Self::Prev),
            "stop" => Ok(Self::Stop),
            other => Err(format!("Unsupported media_key: '{other}'")),
        }
    }
}

pub fn lock_pc() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::Shutdown::LockWorkStation;
        unsafe {
            LockWorkStation().map_err(|e| format!("LockWorkStation failed: {e}"))?;
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("lock_pc is Windows-only".to_string())
    }
}

/// Calls Win32 `SetSuspendState(0, 0, 0)` directly (no `rundll32`).
pub fn sleep_pc() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "powrprof")]
        extern "system" {
            fn SetSuspendState(hibernate: i32, force_critical: i32, disable_wake_event: i32) -> i32;
        }
        let ok = unsafe { SetSuspendState(0, 0, 0) };
        if ok != 0 {
            Ok(())
        } else {
            Err("SetSuspendState returned 0".to_string())
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("sleep_pc is Windows-only".to_string())
    }
}

/// Graceful shutdown using `/s /t 0` WITHOUT `/f` (phone confirmation is the grace step).
pub fn shutdown_pc() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("shutdown")
            .creation_flags(0x08000000)
            .args(["/s", "/t", "0"])
            .spawn()
            .map_err(|e| format!("shutdown failed: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("shutdown_pc is Windows-only".to_string())
    }
}

/// Graceful restart using `/r /t 0` WITHOUT `/f` (phone confirmation is the grace step).
pub fn restart_pc() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("shutdown")
            .creation_flags(0x08000000)
            .args(["/r", "/t", "0"])
            .spawn()
            .map_err(|e| format!("restart failed: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("restart_pc is Windows-only".to_string())
    }
}

pub fn set_volume(level_0_to_100: f32) -> Result<f32, String> {
    if !level_0_to_100.is_finite() {
        return Err("volume level must be finite".to_string());
    }
    let clamped = level_0_to_100.clamp(0.0, 100.0);
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
        use windows::Win32::Media::Audio::{
            eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("COM error: {e}"))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .map_err(|e| format!("Audio endpoint error: {e}"))?;
            let volume: IAudioEndpointVolume = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Volume interface error: {e}"))?;
            volume
                .SetMasterVolumeLevelScalar(clamped / 100.0, std::ptr::null())
                .map_err(|e| format!("SetMasterVolumeLevelScalar error: {e}"))?;
        }
        Ok(clamped)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = clamped;
        Err("set_volume is Windows-only".to_string())
    }
}

pub fn toggle_mute() -> Result<bool, String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
        use windows::Win32::Media::Audio::{
            eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("COM error: {e}"))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .map_err(|e| format!("Audio endpoint error: {e}"))?;
            let volume: IAudioEndpointVolume = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Volume interface error: {e}"))?;
            let currently_muted = volume
                .GetMute()
                .map_err(|e| format!("GetMute error: {e}"))?
                .as_bool();
            let next = !currently_muted;
            volume
                .SetMute(next, std::ptr::null())
                .map_err(|e| format!("SetMute error: {e}"))?;
            Ok(next)
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("toggle_mute is Windows-only".to_string())
    }
}

pub fn send_media_key(key: MediaKeyAction) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            keybd_event, KEYEVENTF_KEYUP, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
            VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP,
        };
        let vk = match key {
            MediaKeyAction::PlayPause => VK_MEDIA_PLAY_PAUSE,
            MediaKeyAction::Next => VK_MEDIA_NEXT_TRACK,
            MediaKeyAction::Prev => VK_MEDIA_PREV_TRACK,
            MediaKeyAction::Stop => VK_MEDIA_STOP,
        };
        unsafe {
            keybd_event(vk.0 as u8, 0, Default::default(), 0);
            keybd_event(vk.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = key;
        Err("send_media_key is Windows-only".to_string())
    }
}

/// Computes the lowercase hex SHA-256 of a file using streaming reads (low RAM overhead).
pub fn file_sha256_hex(path: &std::path::Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path).map_err(|e| format!("open file for hash: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("read file for hash: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Launches ONLY an app approved inside Rust's own allowlist table.
/// Verifies existence and optional pinned SHA-256 hash before launching.
/// Never accepts executable paths or arguments from the remote payload.
pub fn launch_allowlisted_app(app: &AllowlistedApp) -> Result<(), String> {
    let path = std::path::Path::new(&app.executable_path);
    if !path.exists() {
        return Err("Allowlisted executable no longer exists on disk".to_string());
    }
    if let Some(expected_hash) = app.sha256.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let actual = file_sha256_hex(path)?;
        if !actual.eq_ignore_ascii_case(expected_hash) {
            return Err("Allowlisted executable SHA-256 mismatch (file changed since approval)".to_string());
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;

        unsafe {
            let file = HSTRING::from(&app.executable_path);
            let op = HSTRING::from("open");
            // Parameters intentionally None — never pass remote arguments.
            let result = ShellExecuteW(
                HWND(std::ptr::null_mut()),
                PCWSTR(op.as_ptr()),
                PCWSTR(file.as_ptr()),
                None,
                None,
                SW_SHOW,
            );
            if (result.0 as isize) <= 32 {
                return Err(format!("ShellExecuteW failed with code {}", result.0 as isize));
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("launch_allowlisted_app is Windows-only".to_string())
    }
}
