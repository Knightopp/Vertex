mod commands;
mod db;
mod discord;
#[cfg(target_os = "windows")]
mod hash_service;
#[cfg(target_os = "windows")]
mod icon_service;
#[cfg(target_os = "windows")]
mod metadata_extractor;
#[cfg(target_os = "windows")]
mod window_enum;

use commands::migration::migrate_old_data;
use commands::system::get_idle_duration_ms;
use db::Database;
use discord::{DiscordIpcClientWrapper, DiscordState};
use std::sync::Mutex;
#[cfg(desktop)]
use tauri::menu::{Menu, MenuItem};
use tauri::{Emitter, Manager, State};
#[cfg(desktop)]
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, ShortcutState};

struct DeepLinkState(Mutex<Option<String>>);

#[tauri::command]
fn get_deep_link(state: State<DeepLinkState>) -> Option<String> {
    state.0.lock().unwrap().take()
}

#[cfg(desktop)]
fn show_command_bar_window(cmd_win: &tauri::WebviewWindow) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{HWND, POINT};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetCursorPos, GetSystemMetrics, GetForegroundWindow, GetWindowThreadProcessId,
            SetWindowPos, SetForegroundWindow, BringWindowToTop,
            HWND_TOPMOST, SWP_SHOWWINDOW,
            SM_CXSCREEN, SM_CYSCREEN
        };
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};

        let mut pt = POINT { x: 0, y: 0 };
        unsafe { 
            let _ = GetCursorPos(&mut pt); 
            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            let win_w = 580;
            let win_h = 350;

            let target_x = (pt.x - (win_w / 2)).max(16).min(screen_w - win_w - 16);
            let target_y = (pt.y - 30).max(16).min(screen_h - win_h - 16);

            let _ = cmd_win.set_position(tauri::PhysicalPosition::new(target_x, target_y));
            let _ = cmd_win.show();
            let _ = cmd_win.set_always_on_top(true);
            let _ = cmd_win.set_focus();

            if let Ok(hwnd_raw) = cmd_win.hwnd() {
                let target_hwnd = HWND(hwnd_raw.0 as _);
                let fg_hwnd = GetForegroundWindow();
                let mut fg_pid = 0;
                let fg_thread = GetWindowThreadProcessId(fg_hwnd, Some(&mut fg_pid));
                let current_thread = GetCurrentThreadId();

                if fg_thread != current_thread && fg_thread != 0 {
                    let _ = AttachThreadInput(current_thread, fg_thread, true);
                    let _ = SetWindowPos(target_hwnd, HWND_TOPMOST, target_x, target_y, win_w, win_h, SWP_SHOWWINDOW);
                    let _ = BringWindowToTop(target_hwnd);
                    let _ = SetForegroundWindow(target_hwnd);
                    let _ = AttachThreadInput(current_thread, fg_thread, false);
                } else {
                    let _ = SetWindowPos(target_hwnd, HWND_TOPMOST, target_x, target_y, win_w, win_h, SWP_SHOWWINDOW);
                    let _ = BringWindowToTop(target_hwnd);
                    let _ = SetForegroundWindow(target_hwnd);
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd_win.show();
        let _ = cmd_win.set_always_on_top(true);
        let _ = cmd_win.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_http::init())
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                window.hide().unwrap();
                api.prevent_close();
                let _ = window.emit("app:tray-mode", true);
                #[cfg(target_os = "windows")]
                commands::system::trim_memory();
            }
            _ => {}
        })
        .setup(|app| {
            println!("ARGS: {:?}", std::env::args().collect::<Vec<_>>());

            app.manage(DeepLinkState(Mutex::new(None)));
            app.manage(DiscordState(Mutex::new(DiscordIpcClientWrapper::new())));
            let db = Database::new(app.handle()).expect("Failed to initialize database");
            app.manage(Mutex::new(db));
            if let Ok(remote_state) = commands::remote::RemoteState::init(app.handle()) {
                app.manage(remote_state);
            }

            let args: Vec<String> = std::env::args().collect();
            let is_autostart = args.iter().any(|a| a == "--hidden");
            if let Some(window) = app.get_webview_window("main") {
                if is_autostart {
                    let _ = window.hide();
                    let _ = window.emit("app:tray-mode", true);
                    #[cfg(target_os = "windows")]
                    commands::system::trim_memory();
                } else {
                    let _ = window.show();
                    let _ = window.emit("app:tray-mode", false);
                }
            }

            #[cfg(desktop)]
            {
                // Configure tray menu
                let quit_i = MenuItem::with_id(app, "quit", "Quit Vertex", true, None::<&str>).unwrap();
                let show_i =
                    MenuItem::with_id(app, "show", "Open Dashboard", true, None::<&str>).unwrap();
                let menu = Menu::with_items(app, &[&show_i, &quit_i]).unwrap();

                if let Some(tray) = app.tray_by_id("main") {
                    tray.set_menu(Some(menu)).unwrap();
                    tray.on_menu_event(|app, event| match event.id.as_ref() {
                        "quit" => {
                            app.exit(0);
                        }
                        "show" => {
                            if let Some(window) = app.get_webview_window("main") {
                                window.show().unwrap();
                                window.unminimize().unwrap();
                                window.set_focus().unwrap();
                                let _ = window.emit("app:tray-mode", false);
                            }
                        }
                        _ => {}
                    });
                    tray.on_tray_icon_event(|tray, event| match event {
                        tauri::tray::TrayIconEvent::Click {
                            button: tauri::tray::MouseButton::Left,
                            button_state: tauri::tray::MouseButtonState::Up,
                            ..
                        } => {
                            let app = tray.app_handle();
                            if let Some(window) = app.get_webview_window("main") {
                                if window.is_visible().unwrap_or(false) {
                                    window.hide().unwrap();
                                    let _ = window.emit("app:tray-mode", true);
                                    #[cfg(target_os = "windows")]
                                    commands::system::trim_memory();
                                } else {
                                    window.show().unwrap();
                                    window.unminimize().unwrap();
                                    window.set_focus().unwrap();
                                    let _ = window.emit("app:tray-mode", false);
                                }
                            }
                        }
                        _ => {}
                    });
                }
            }

            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            // Register Ctrl+Alt+Space globally in Rust for reliability
            #[cfg(desktop)]
            {
                let handle = app.handle().clone();
                app.handle()
                    .global_shortcut()
                    .on_shortcut(
                        tauri_plugin_global_shortcut::Shortcut::new(
                            Some(Modifiers::CONTROL | Modifiers::ALT),
                            Code::Space,
                        ),
                        move |_app, _shortcut, event| {
                            if event.state() == ShortcutState::Pressed {
                                if let Some(cmd_win) = handle.get_webview_window("agent-command-bar") {
                                    let is_visible = cmd_win.is_visible().unwrap_or(false);
                                    if is_visible {
                                        let _ = cmd_win.hide();
                                    } else {
                                        show_command_bar_window(&cmd_win);
                                    }
                                } else {
                                    // Build on demand only when shortcut is pressed
                                    if let Ok(cmd_win) = tauri::WebviewWindowBuilder::new(
                                        &handle,
                                        "agent-command-bar",
                                        tauri::WebviewUrl::App("/?w=cmd".into()),
                                    )
                                    .title("Vertex Command Bar")
                                    .inner_size(580.0, 350.0)
                                    .resizable(false)
                                    .decorations(false)
                                    .transparent(true)
                                    .always_on_top(true)
                                    .skip_taskbar(true)
                                    .shadow(false)
                                    .visible(false)
                                    .build()
                                    {
                                        show_command_bar_window(&cmd_win);
                                    } else {
                                        let _ = handle.emit("agent-toggle", ());
                                    }
                                }
                            }
                        },
                    )
                    .ok();
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::process::get_running_processes,
            commands::process::get_process_by_pid,
            commands::process::get_process_icon,
            commands::process::get_active_window,
            commands::system::get_battery_status,
            get_idle_duration_ms,
            migrate_old_data,
            commands::system::set_autostart,
            commands::system::launch_game,
            get_deep_link,
            commands::discord::update_discord_presence,
            commands::discord::clear_discord_presence,
            commands::agent::execute_system_action,
            commands::process::focus_window,
            commands::process::minimize_window,
            commands::process::maximize_window,
            commands::process::close_window,
            commands::process::force_close_process,
            commands::process::kill_by_name,
            commands::process::get_now_playing,
            commands::process::restore_window,
            commands::process::move_window,
            commands::system::lock_pc,
            commands::system::shutdown_pc,
            commands::system::sleep_pc,
            commands::system::get_installed_apps,
            commands::system::set_volume,
            commands::system::mute_volume,
            commands::system::take_screenshot,
            commands::system::start_recording,
            commands::system::stop_recording,
            commands::system::trim_memory,
            commands::remote::remote_get_status,
            commands::remote::remote_set_enabled,
            commands::remote::remote_create_pairing,
            commands::remote::remote_list_devices,
            commands::remote::remote_revoke_device,
            commands::remote::remote_list_audit,
            commands::remote::remote_list_allowlist,
            commands::remote::remote_approve_app,
            commands::remote::remote_remove_allowlist_app,
            commands::remote::remote_get_live_view_status,
            commands::remote::remote_get_supabase_status,
            commands::remote::remote_configure_supabase,
            commands::remote::remote_clear_supabase,
            commands::remote::remote_create_pin_pairing,
            commands::remote::remote_get_pin_pairing,
            commands::remote::remote_list_pending_pairings,
            commands::remote::remote_approve_pending_pairing,
            commands::remote::remote_reject_pending_pairing,
        ]);

    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let has_deep_link = args.iter().any(|a| a.starts_with("vazorism://"));
            if let Some(url) = args.iter().find(|a| a.starts_with("vazorism://")) {
                let _ = std::fs::write(
                    "C:\\Users\\ABHIRAM C S\\Desktop\\Tracker\\exported\\debug_deep_link.txt",
                    url,
                );
                let state: State<DeepLinkState> = app.state();
                *state.0.lock().unwrap() = Some(url.clone());
            }

            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
                let _ = window.emit("app:tray-mode", false);
                if has_deep_link {
                    let _ = window.emit("deep-link-received", args.clone());
                }
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build());

    builder
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
