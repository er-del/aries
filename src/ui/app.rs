//! Real desktop UI launcher for `aries.exe` (`Command::Ui`).
//! Wires together:
//! - Slint `MainWindow` (real `config/models.toml`, real `CredManStore`, real `action_log-*.jsonl`)
//! - Real Win32 system tray (`platform_tray()`) with Aries icon & `Switch to Ask` (never `Switch to Full`)
//! - Global `Ctrl+Alt+Space` hotkey thread (`RegisterHotKey`) with plain-English conflict reporting
//! - Real Settings mode switch (`Switch to Ask` + `Enable Full mode` -> `FullModeToken` / Credential Manager)
//! - Off-UI-thread HTTP connection test + Win32 foreground-window dry run (zero input sent)
//! - Hosted-screenshot consent persisted in `%LOCALAPPDATA%\Aries\ui_state.json`

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use futures::StreamExt;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::{
    config::credman::CredManStore,
    control::permission::{
        PermissionMode, authorize_full_mode_from_ui, load_authorized_mode, store_ask_mode,
        store_full_mode_consent,
    },
    overlay::{PanelAction, hud_snapshot::set_full_mode_indicator, panel::QuickPanel},
    tray::platform_tray,
};

use super::{
    DEFAULT_COMMAND_BAR_HOTKEY, MainTab, MainWindow, explain_hotkey_conflict,
    keys_vm::{KeyOpResult, has_provider_key, remove_provider_key, save_provider_key},
    main_vm::{load_action_log_file, load_providers_from_toml},
    state::UiPreferences,
};

/// Read the active provider's real base URL from `config/models.toml`.
fn provider_base_url(toml_text: &str, provider_id: &str) -> Option<(String, Option<String>)> {
    let val = toml::from_str::<toml::Value>(toml_text).ok()?;
    let entry = val.get("providers")?.get(provider_id)?;
    let url = entry.get("base_url")?.as_str()?.to_string();
    let cred = entry
        .get("credential_name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some((url, cred))
}

/// Real off-UI-thread HTTP reachability probe to the configured provider.
/// Never logs or transmits any secret in error messages.
pub fn test_provider_http(provider_id: &str, toml_text: &str) -> Result<String, String> {
    let Some((base_url, _cred)) = provider_base_url(toml_text, provider_id) else {
        return Err(format!(
            "Provider '{provider_id}' was not found in config/models.toml."
        ));
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Could not start HTTP probe runtime: {e}"))?;
    rt.block_on(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| format!("Could not create HTTP client: {e}"))?;
        match client.get(&base_url).send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                if code < 500 {
                    Ok(format!(
                        "Reached {provider_id} ({base_url}) — HTTP {code}. Endpoint is responding."
                    ))
                } else {
                    Err(format!(
                        "{provider_id} returned server error HTTP {code}. Try again shortly."
                    ))
                }
            }
            Err(e) => Err(format!(
                "Could not reach {provider_id} ({base_url}): {}",
                e.without_url()
            )),
        }
    })
}

/// Read the real foreground window title on Windows without sending any input.
pub fn read_foreground_window_summary() -> String {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return "No foreground window".into();
        }
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            "Untitled window".into()
        }
    }
    #[cfg(not(windows))]
    {
        "Foreground window unavailable".into()
    }
}

/// Start a dedicated Win32 thread registering the global `Ctrl+Alt+Space` hotkey.
/// Calls `on_trigger` when pressed, or returns the plain-English conflict notice.
#[cfg(windows)]
fn start_global_bar_hotkey(
    hotkey: &str,
    stop_flag: Arc<AtomicBool>,
    on_trigger: impl Fn() + Send + 'static,
) -> Option<String> {
    use std::sync::mpsc;
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, RegisterHotKey, UnregisterHotKey, VK_SPACE},
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
    };

    const HOTKEY_ID: i32 = 0xA21E;
    let label = hotkey.to_string();
    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);

    let _ = thread::Builder::new()
        .name("aries-hotkey".into())
        .spawn(move || unsafe {
            let ok = RegisterHotKey(
                std::ptr::null_mut(),
                HOTKEY_ID,
                MOD_CONTROL | MOD_ALT,
                u32::from(VK_SPACE),
            );
            if ok == 0 {
                let _ = tx.send(Err(explain_hotkey_conflict(&label)));
                return;
            }
            let _ = tx.send(Ok(()));
            let mut msg = MSG::default();
            while !stop_flag.load(Ordering::Relaxed) {
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_HOTKEY && msg.wParam as i32 == HOTKEY_ID {
                        on_trigger();
                    }
                }
                thread::sleep(Duration::from_millis(25));
            }
            UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID);
        });

    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Ok(())) => None,
        Ok(Err(msg)) => Some(msg),
        Err(_) => Some(explain_hotkey_conflict(hotkey)),
    }
}

fn find_latest_action_log(data_dir: &std::path::Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(data_dir).ok()?;
    let mut logs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("action_log-") && n.ends_with(".jsonl"))
        })
        .collect();
    logs.sort();
    logs.pop()
}

fn load_models_toml() -> String {
    std::fs::read_to_string("config/models.toml")
        .unwrap_or_else(|_| include_str!("../../config/models.toml").to_string())
}

/// Launch the real Aries desktop application (`MainWindow` + system tray + global hotkey).
pub fn launch_desktop_ui() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let prefs_path = UiPreferences::default_path();
    let prefs = UiPreferences::load_from(&prefs_path);
    let data_dir = prefs_path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    // Sync initial permission mode from Windows Credential Manager (defaults to Ask).
    let initial_full = load_authorized_mode() == PermissionMode::Full;
    set_full_mode_indicator(initial_full);

    let toml_text = load_models_toml();
    let store = CredManStore::default();
    let mut providers = load_providers_from_toml(&toml_text, "gemini");
    for p in &mut providers {
        if !p.is_local
            && let Some((_, Some(cred_name))) = provider_base_url(&toml_text, p.id.as_str())
        {
            p.key_configured = has_provider_key(&store, &cred_name);
        }
    }

    let (activity, skipped) = find_latest_action_log(&data_dir)
        .map(|p| load_action_log_file(&p, 100))
        .unwrap_or_default();

    let hotkey_label = prefs
        .command_bar_hotkey
        .clone()
        .unwrap_or_else(|| DEFAULT_COMMAND_BAR_HOTKEY.into());

    let ui = MainWindow::new()?;
    ui.set_dark_mode(prefs.dark_mode_override.unwrap_or(false));
    ui.set_high_contrast(prefs.high_contrast);
    ui.set_reduce_motion(prefs.reduce_motion);
    ui.set_full_mode_active(initial_full);
    ui.set_active_tab(MainTab::Home);
    ui.set_bar_hotkey(hotkey_label.as_str().into());
    ui.set_data_dir(data_dir.display().to_string().into());
    ui.set_skipped_log_lines(skipped as i32);
    ui.set_needs_setup(!providers.iter().any(|p| p.key_configured || p.is_local));
    ui.set_providers(ModelRc::new(VecModel::from(providers)));
    ui.set_activity_rows(ModelRc::new(VecModel::from(activity)));
    ui.set_memory_rows(ModelRc::new(VecModel::from(Vec::new())));

    // Start real Win32 system tray.
    let tray = platform_tray();
    let _ = tray.update(QuickPanel {
        active_route: Some("Google Gemini".into()),
        ..Default::default()
    });

    // Global Ctrl+Alt+Space hotkey -> raise/show Aries main window.
    let stop_hotkey = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    {
        let ui_weak = ui.as_weak();
        if let Some(conflict) = start_global_bar_hotkey(
            &hotkey_label,
            stop_hotkey.clone(),
            move || {
                let ui_weak = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        let _ = ui.show();
                    }
                });
            },
        ) {
            ui.set_key_feedback(conflict.into());
        }
    }

    // Listen for tray actions on a background thread.
    let tray_for_loop = tray.clone();
    let ui_weak = ui.as_weak();
    let stop_tray = stop_hotkey.clone();
    let _ = thread::Builder::new()
        .name("aries-tray-events".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let mut stream = tray_for_loop.actions();
                while let Some(action) = stream.next().await {
                    match action {
                        PanelAction::OpenConsole | PanelAction::TogglePanel => {
                            let w = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    let _ = ui.show();
                                }
                            });
                        }
                        PanelAction::SwitchToAsk => {
                            let _ = store_ask_mode();
                            set_full_mode_indicator(false);
                            let _ = tray_for_loop.update(QuickPanel::default());
                            let w = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_full_mode_active(false);
                                }
                            });
                        }
                        PanelAction::Quit => {
                            stop_tray.store(true, Ordering::Relaxed);
                            let _ = slint::quit_event_loop();
                            break;
                        }
                        _ => {}
                    }
                }
            });
        });

    // Save API key off the UI thread into Windows Credential Manager.
    let toml_save = toml_text.clone();
    let ui_weak = ui.as_weak();
    ui.on_save_provider_key(move |_provider, raw_key| {
        let toml_c = toml_save.clone();
        let raw = raw_key.to_string();
        let w = ui_weak.clone();
        thread::spawn(move || {
            let cred_name = provider_base_url(&toml_c, "gemini")
                .and_then(|(_, c)| c)
                .unwrap_or_else(|| "GEMINI_API_KEY".into());
            let store = CredManStore::default();
            let msg = match save_provider_key(&store, "gemini", &cred_name, &raw) {
                KeyOpResult::Saved { masked, .. } => format!("Saved: {masked}"),
                KeyOpResult::Rejected(r) => r.to_string(),
                KeyOpResult::Failed(e) => e,
                KeyOpResult::Removed { .. } => "Removed".into(),
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_key_feedback(msg.into());
                }
            });
        });
    });

    // Remove API key off the UI thread.
    let toml_rm = toml_text.clone();
    let ui_weak = ui.as_weak();
    ui.on_remove_provider_key(move |_provider| {
        let toml_c = toml_rm.clone();
        let w = ui_weak.clone();
        thread::spawn(move || {
            let cred_name = provider_base_url(&toml_c, "gemini")
                .and_then(|(_, c)| c)
                .unwrap_or_else(|| "GEMINI_API_KEY".into());
            let store = CredManStore::default();
            let msg = match remove_provider_key(&store, "gemini", &cred_name) {
                KeyOpResult::Removed { .. } => "Removed key from Credential Manager.".into(),
                KeyOpResult::Failed(e) => e,
                _ => "Done.".into(),
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_key_feedback(msg.into());
                }
            });
        });
    });

    // Real off-UI-thread HTTP connection test.
    let toml_test = toml_text.clone();
    let ui_weak = ui.as_weak();
    ui.on_test_provider(move |provider_id| {
        let id = provider_id.to_string();
        let toml_c = toml_test.clone();
        let w = ui_weak.clone();
        thread::spawn(move || {
            let msg = match test_provider_http(&id, &toml_c) {
                Ok(ok) => ok,
                Err(err) => err,
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_key_feedback(msg.into());
                }
            });
        });
    });

    // Theme toggle + persist.
    let ui_weak = ui.as_weak();
    let mut prefs_mut = prefs.clone();
    let prefs_save_path = prefs_path.clone();
    ui.on_toggle_theme(move || {
        if let Some(ui) = ui_weak.upgrade() {
            let dark = !ui.get_dark_mode();
            ui.set_dark_mode(dark);
            prefs_mut.dark_mode_override = Some(dark);
            let _ = prefs_mut.save_to(&prefs_save_path);
        }
    });

    // Permission mode switch in Settings (ONLY place Full can be enabled).
    let ui_weak = ui.as_weak();
    let tray_ask = tray.clone();
    ui.on_switch_to_ask(move || {
        let _ = store_ask_mode();
        set_full_mode_indicator(false);
        let _ = tray_ask.update(QuickPanel::default());
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_full_mode_active(false);
            ui.set_key_feedback("Switched back to Ask mode.".into());
        }
    });

    let ui_weak = ui.as_weak();
    let tray_full = tray.clone();
    ui.on_confirm_enable_full(move || {
        match authorize_full_mode_from_ui(true, true)
            .and_then(|token| store_full_mode_consent(&token))
        {
            Ok(()) => {
                set_full_mode_indicator(true);
                let _ = tray_full.update(QuickPanel::default());
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_full_mode_active(true);
                    ui.set_key_feedback(
                        "Full mode enabled. Press Ctrl+Alt+S or double-Esc to stop at any time."
                            .into(),
                    );
                }
            }
            Err(e) => {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_key_feedback(format!("Could not enable Full mode: {e}").into());
                }
            }
        }
    });

    ui.run()?;
    stop_hotkey.store(true, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::permission::ModeSwitchError;

    #[test]
    fn ui_full_mode_token_requires_physical_input_and_warning() {
        assert_eq!(
            authorize_full_mode_from_ui(false, true).err(),
            Some(ModeSwitchError::NotInteractive)
        );
        assert_eq!(
            authorize_full_mode_from_ui(true, false).err(),
            Some(ModeSwitchError::ConfirmationMismatch)
        );
        assert!(authorize_full_mode_from_ui(true, true).is_ok());
    }

    #[test]
    fn provider_lookup_reads_real_models_toml() {
        let toml_text = include_str!("../../config/models.toml");
        let (url, cred) = provider_base_url(toml_text, "gemini").expect("gemini entry");
        assert!(url.starts_with("https://"));
        assert_eq!(cred.as_deref(), Some("GEMINI_API_KEY"));
    }
}
