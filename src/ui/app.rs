//! Real desktop UI launcher for `aries.exe` (`Command::Ui`).
//! Wires together:
//! - Frameless, per-pixel transparent, always-on-top `surface_win32` (Orb/Pill/Panel)
//!   opened on `Alt+A` with cursor focused in the text box
//! - Command adapter (`executor.rs`) routing user commands through the in-process
//!   `Host` control plane (`Host` -> `ControlHandle` -> `Owner` -> `instant::parse_aries` /
//!   Brain -> `PolicyGate` / permission gate / preflight / `Driver` / verification / logging)
//! - Global `Alt+S` stop hotkey + `Stop` button + Tray `Stop`/`Pause`/`Resume`/`Quit`
//! - Slint `MainWindow` (hides to tray on close; Quit lives in tray)
//! - Real `ConfirmPromptWindow` connected to `physical_gate` (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`)
//! - First-run `SetupWizardWindow` auto-launched when setup hasn't completed or been skipped
//! - Real Win32 system tray (`platform_tray()`) with Aries icon & `Switch to Ask` (never `Switch to Full`)

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use futures::StreamExt;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::ui::{ScheduleRow, SessionRow};
use crate::{
    config::credman::CredManStore,
    control::{
        permission::{
            ActionSource, PermissionMode, authorize_full_mode_from_ui, load_authorized_mode,
            store_ask_mode, store_full_mode_consent,
        },
        physical_gate::{PHYSICAL_INPUT_WINDOW_MS, is_hook_active, is_recent_physical_input},
    },
    overlay::{PanelAction, hud_snapshot::set_full_mode_indicator, panel::QuickPanel},
    telemetry::ActionOutcome,
    tray::platform_tray,
};

use super::{
    ConfirmPromptWindow, DEFAULT_COMMAND_BAR_HOTKEY, DEFAULT_MIC_HOTKEY, DEFAULT_STOP_HOTKEY,
    MainTab, MainWindow, SetupWizardWindow, SurfaceState,
    confirm::{ConfirmationController, TargetFingerprint},
    executor::{
        CommandOutcome, execute_surface_command_with_style, execution_mode_for_style,
        find_latest_telemetry_action_log, log_action,
    },
    explain_hotkey_conflict,
    keys_vm::{
        KeyOpResult, has_provider_key, remove_provider_key, save_provider_key,
        test_provider_key_live,
    },
    main_vm::{load_action_log_file, load_providers_from_toml},
    memory_vm::MemoryViewModel,
    sessions::SessionStore,
    setup::{
        SetupWizardController, detect_local_endpoints, screenshot_decline_notice,
        set_hosted_screenshot_consent,
    },
    state::UiPreferences,
    surface_win32::{
        SurfaceConfirm, SurfaceEvent, SurfaceHandle, SurfaceInit, SurfaceRecent, spawn_surface,
    },
};

/// Read the active provider's real base URL and credential name from `config/models.toml`.
fn provider_base_url(toml_text: &str, provider_id: &str) -> Option<(String, Option<String>)> {
    let val = crate::ui::main_vm::cached_models_toml(toml_text)?;
    let entry = val.get("providers")?.get(provider_id)?;
    let url = entry.get("base_url")?.as_str()?.to_string();
    let cred = entry
        .get("credential_name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some((url, cred))
}

/// Real authenticated API-key test (checks key validity, not just HTTP reachability).
pub fn test_provider_http(provider_id: &str, toml_text: &str) -> Result<String, String> {
    let store = CredManStore::default();
    test_provider_key_live(provider_id, toml_text, &store)
}

/// Capture `(hwnd, title)` for the real foreground window, ignoring Aries's own windows.
/// Read-only display helper only; action-time own-window enforcement lives in `control`.
pub fn capture_external_foreground() -> (Option<isize>, String) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
        };
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return (None, "No foreground window".into());
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == std::process::id() {
            return (None, String::new());
        }
        let raw = hwnd as isize;
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let title = if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            "Untitled window".into()
        };
        (Some(raw), title)
    }
    #[cfg(not(windows))]
    {
        (None, String::new())
    }
}

/// Read the real foreground window title on Windows without sending any input.
/// Masks password managers, authenticators, wallets, and sensitive sites.
pub fn read_foreground_window_summary() -> String {
    let (_, title) = capture_external_foreground();
    if title.is_empty() {
        "Active window".into()
    } else if crate::privacy_shield::is_sensitive_app_or_title(None, Some(&title)) {
        "Protected window".into()
    } else {
        title
    }
}

type EscapeStopCallback = Arc<dyn Fn() + Send + Sync>;
type EscapeStopSlot = Arc<Mutex<Option<EscapeStopCallback>>>;

#[cfg(windows)]
fn wait_for_stop_or_message(stop_event: isize, timeout_ms: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        UI::WindowsAndMessaging::{MsgWaitForMultipleObjects, QS_ALLINPUT},
    };
    let h = stop_event as HANDLE;
    if h.is_null() {
        return false;
    }
    let rc = unsafe { MsgWaitForMultipleObjects(1, &h, 0, timeout_ms, QS_ALLINPUT) };
    rc == WAIT_OBJECT_0
}

#[cfg(windows)]
static HOOK_STOP_EVENT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static HOTKEY_STOP_EVENT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
fn signal_win32_message_loops() {
    use windows_sys::Win32::{Foundation::HANDLE, System::Threading::SetEvent};
    for slot in [&HOOK_STOP_EVENT, &HOTKEY_STOP_EVENT] {
        let raw = slot.load(Ordering::Acquire);
        if raw != 0 {
            unsafe { SetEvent(raw as HANDLE) };
        }
    }
}

/// Install lightweight Win32 `WH_KEYBOARD_LL` + `WH_MOUSE_LL` hooks so
/// `control::physical_gate` is the single attestation path for real physical vs injected input.
/// Pressing physical `Esc` during an active task invokes `escape_stop` (routed to `Host::stop`).
#[cfg(windows)]
fn start_physical_input_hooks(
    stop_flag: Arc<AtomicBool>,
    active_task: Arc<AtomicBool>,
    escape_stop: EscapeStopSlot,
) -> bool {
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::VK_ESCAPE,
            WindowsAndMessaging::{
                CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
                LLKHF_LOWER_IL_INJECTED, LLKHF_UP, LLMHF_INJECTED, LLMHF_LOWER_IL_INJECTED, MSG,
                MSLLHOOKSTRUCT, PM_REMOVE, PeekMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
                WH_KEYBOARD_LL, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
                WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
            },
        },
    };

    static ESC_ACTIVE: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();
    static ESC_STOP: std::sync::OnceLock<EscapeStopSlot> = std::sync::OnceLock::new();
    let _ = ESC_ACTIVE.set(active_task);
    let _ = ESC_STOP.set(escape_stop);

    unsafe extern "system" fn kb_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let ev = unsafe { &*(lp as *const KBDLLHOOKSTRUCT) };
            let pressed = ev.flags & LLKHF_UP == 0;
            let own_synthetic = ev.dwExtraInfo == crate::desktop::win32::INPUT_MARKER;
            let injected = ev.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0;
            if pressed && !own_synthetic {
                if injected {
                    crate::control::physical_gate::record_injected_event();
                } else {
                    crate::control::physical_gate::record_physical_press();
                    if ev.vkCode == u32::from(VK_ESCAPE) {
                        if ESC_ACTIVE
                            .get()
                            .is_some_and(|flag| flag.load(Ordering::Acquire))
                            && let Some(cb) = ESC_STOP
                                .get()
                                .and_then(|m| m.lock().ok().and_then(|g| g.clone()))
                        {
                            thread::spawn(move || cb());
                        }
                    } else {
                        crate::control::physical_gate::record_physical_key();
                    }
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
    }

    unsafe extern "system" fn ms_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let msg = wp as u32;
            if matches!(
                msg,
                WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONDOWN
                    | WM_RBUTTONUP
                    | WM_MBUTTONDOWN
                    | WM_MBUTTONUP
            ) {
                let ev = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
                let injected = ev.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0;
                if injected {
                    crate::control::physical_gate::record_injected_event();
                } else {
                    crate::control::physical_gate::record_physical_press();
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
    }

    let (tx, rx) = mpsc::sync_channel::<bool>(1);
    let _ = thread::Builder::new()
        .name("aries-physical-gate".into())
        .spawn(move || unsafe {
            let hmod = GetModuleHandleW(std::ptr::null());
            let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hmod, 0);
            let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(ms_proc), hmod, 0);
            if kb.is_null() || ms.is_null() {
                if !kb.is_null() {
                    UnhookWindowsHookEx(kb);
                }
                if !ms.is_null() {
                    UnhookWindowsHookEx(ms);
                }
                crate::control::physical_gate::set_hook_active(false);
                let _ = tx.send(false);
                return;
            }
            crate::control::physical_gate::set_hook_active(true);
            let _ = tx.send(true);
            let stop_ev = windows_sys::Win32::System::Threading::CreateEventW(
                std::ptr::null(),
                1,
                0,
                std::ptr::null(),
            );
            HOOK_STOP_EVENT.store(stop_ev as isize, Ordering::Release);
            let mut msg = MSG::default();
            while !stop_flag.load(Ordering::Relaxed) {
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {}
                if !stop_ev.is_null() {
                    if wait_for_stop_or_message(stop_ev as isize, u32::MAX) {
                        break;
                    }
                } else {
                    thread::sleep(Duration::from_millis(16));
                }
            }
            HOOK_STOP_EVENT.store(0, Ordering::Release);
            if !stop_ev.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(stop_ev);
            }
            crate::control::physical_gate::set_hook_active(false);
            UnhookWindowsHookEx(kb);
            UnhookWindowsHookEx(ms);
        });

    rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

#[cfg(windows)]
fn start_global_hotkeys(
    hotkey: &str,
    stop_flag: Arc<AtomicBool>,
    on_bar: impl Fn() + Send + 'static,
    on_stop: impl Fn() + Send + 'static,
    on_mic: impl Fn() + Send + 'static,
) -> Option<String> {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{MOD_ALT, RegisterHotKey, UnregisterHotKey, VK_SPACE},
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
    };

    const HOTKEY_BAR_ID: i32 = 0xA21E;
    const HOTKEY_STOP_ID: i32 = 0xA21F;
    const HOTKEY_MIC_ID: i32 = 0xA220;
    let label = hotkey.to_string();
    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);

    let _ = thread::Builder::new()
        .name("aries-hotkey".into())
        .spawn(move || unsafe {
            let bar_ok = RegisterHotKey(std::ptr::null_mut(), HOTKEY_BAR_ID, MOD_ALT, b'A' as u32);
            let stop_ok =
                RegisterHotKey(std::ptr::null_mut(), HOTKEY_STOP_ID, MOD_ALT, b'S' as u32);
            if bar_ok == 0 {
                if stop_ok != 0 {
                    UnregisterHotKey(std::ptr::null_mut(), HOTKEY_STOP_ID);
                }
                let _ = tx.send(Err(explain_hotkey_conflict(&label)));
                return;
            }
            let mic_ok = RegisterHotKey(
                std::ptr::null_mut(),
                HOTKEY_MIC_ID,
                MOD_ALT,
                u32::from(VK_SPACE),
            );
            let _ = tx.send(if stop_ok == 0 {
                Err(explain_hotkey_conflict(DEFAULT_STOP_HOTKEY))
            } else if mic_ok == 0 {
                Err(explain_hotkey_conflict(MIC_HOTKEY))
            } else {
                Ok(())
            });
            let stop_ev = windows_sys::Win32::System::Threading::CreateEventW(
                std::ptr::null(),
                1,
                0,
                std::ptr::null(),
            );
            HOTKEY_STOP_EVENT.store(stop_ev as isize, Ordering::Release);
            let mut msg = MSG::default();
            while !stop_flag.load(Ordering::Relaxed) {
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_HOTKEY {
                        if msg.wParam as i32 == HOTKEY_BAR_ID {
                            on_bar();
                        } else if msg.wParam as i32 == HOTKEY_STOP_ID {
                            on_stop();
                        } else if msg.wParam as i32 == HOTKEY_MIC_ID {
                            on_mic();
                        }
                    }
                }
                if !stop_ev.is_null() {
                    if wait_for_stop_or_message(stop_ev as isize, u32::MAX) {
                        break;
                    }
                } else {
                    thread::sleep(Duration::from_millis(12));
                }
            }
            HOTKEY_STOP_EVENT.store(0, Ordering::Release);
            if !stop_ev.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(stop_ev);
            }
            UnregisterHotKey(std::ptr::null_mut(), HOTKEY_BAR_ID);
            if stop_ok != 0 {
                UnregisterHotKey(std::ptr::null_mut(), HOTKEY_STOP_ID);
            }
            if mic_ok != 0 {
                UnregisterHotKey(std::ptr::null_mut(), HOTKEY_MIC_ID);
            }
        });

    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Ok(())) => None,
        Ok(Err(msg)) => Some(msg),
        Err(_) => Some(explain_hotkey_conflict(hotkey)),
    }
}

const MIC_HOTKEY: &str = DEFAULT_MIC_HOTKEY;

/// Convert a raw permission action summary into short, clear words matching the compact card design.
pub(crate) fn format_confirm_card(
    action_summary: &str,
    category: &str,
    password_refused: bool,
) -> (String, String) {
    if password_refused {
        return (
            "Can't type passwords".into(),
            "Enter passwords yourself for safety.".into(),
        );
    }
    let s = action_summary.trim();
    let lower = s.to_ascii_lowercase();
    let title = if s.is_empty() {
        "Allow this action?".into()
    } else if s.ends_with('?') {
        s.chars().take(42).collect()
    } else {
        let short: String = s.chars().take(36).collect();
        let suffix = if s.chars().count() > 36 { "…" } else { "" };
        format!("{short}{suffix}?")
    };
    let reason =
        if lower.contains("ctrl+w") || lower.contains("control+w") || lower.contains("close tab") {
            "This closes the active tab or window.".into()
        } else if lower.contains("close") || lower.contains("alt+f4") {
            "This closes the current window.".into()
        } else if lower.contains("delete") || lower.contains("remove") || lower.contains("trash") {
            "This might delete something.".into()
        } else if lower.contains("send") || lower.contains("post") || lower.contains("submit") {
            "This might send or post something.".into()
        } else if lower.contains("pay") || lower.contains("buy") || lower.contains("purchase") {
            "This might pay for something.".into()
        } else if lower.contains("install") || category.eq_ignore_ascii_case("installing") {
            "This installs or changes software.".into()
        } else if category.eq_ignore_ascii_case("shellcommand") || lower.contains("run ") {
            "This runs a command on your PC.".into()
        } else {
            "This might send, delete or change something.".into()
        };
    (title, reason)
}

fn build_quick_panel(
    active_route: Option<String>,
    session_state: Option<crate::control::SessionState>,
    sessions: &SessionStore,
) -> QuickPanel {
    QuickPanel {
        active_route,
        session_state,
        active_session_title: Some(sessions.active_title().to_string()),
        sessions: sessions.summaries(),
        ..Default::default()
    }
}

fn session_rows_from_store(store: &SessionStore) -> Vec<SessionRow> {
    store
        .list()
        .iter()
        .map(|s| SessionRow {
            id: s.id.clone().into(),
            title: s.title.clone().into(),
            active: s.id == store.active_id,
            turn_count: s.turns.len() as i32,
        })
        .collect()
}

const DEFAULT_CHATGPT_MODEL: &str = "gpt-6-luna";

/// Single source of truth resolving the valid model ID for `provider_id`.
/// Prevents stale cross-provider leftovers (for example `gemini_live` paired with `gpt-6-luna`).
pub(crate) fn reconcile_provider_and_model(
    toml_text: &str,
    provider_id: &str,
    saved_model: Option<&str>,
    siwc_selected: Option<&str>,
) -> String {
    let (_, default_model, _) = provider_meta(toml_text, provider_id);
    let fallback = if default_model == "—" || default_model.trim().is_empty() {
        if provider_id == "chatgpt_siwc" {
            DEFAULT_CHATGPT_MODEL.to_string()
        } else {
            String::new()
        }
    } else {
        default_model
    };

    if provider_id == "chatgpt_siwc" {
        return siwc_selected
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .or_else(|| {
                saved_model
                    .map(str::trim)
                    .filter(|m| !m.is_empty() && m.to_ascii_lowercase().starts_with("gpt-"))
            })
            .map(str::to_string)
            .unwrap_or(fallback);
    }

    let known = crate::ui::main_vm::load_provider_models_from_toml(toml_text, provider_id);
    if let Some(m) = saved_model.map(str::trim).filter(|m| !m.is_empty()) {
        if known.is_empty() {
            // Dynamic/local providers (Ollama, LM Studio, custom): reject obvious cross-provider slugs.
            let lower = m.to_ascii_lowercase();
            let foreign = lower.starts_with("gpt-6")
                || lower.starts_with("gemini-live")
                || lower.starts_with("gemini-");
            if !foreign {
                return m.to_string();
            }
        } else if known.iter().any(|opt| opt.id == m) {
            return m.to_string();
        }
    }
    fallback
}

/// Resolve a UI `(provider_id, model_id)` selection from `config/models.toml` into an
/// `AppConfig` ready for `RoutePlan::resolve` + `bind`.
///
/// Safety guarantees:
/// - When either `provider_id` or `model_id` is `None`/empty, returns a config with
///   `brain = "disabled"` and `speech = "disabled"` (never defaults to ChatGPT or Gemini).
/// - When `provider_id` is unknown, returns `ModelError::Config` (never falls back).
pub fn app_config_for_ui_selection(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
    custom_endpoint: Option<&str>,
) -> Result<crate::config::AppConfig, crate::models::ModelError> {
    let mut cfg = crate::config::AppConfig::default();
    let pid = provider_id.map(str::trim).filter(|s| !s.is_empty());
    let mid = model_id.map(str::trim).filter(|s| !s.is_empty());
    let (Some(pid), Some(mid)) = (pid, mid) else {
        cfg.routing.brain = "disabled".into();
        cfg.routing.speech = "disabled".into();
        cfg.routing.decide = "local".into();
        cfg.routing.motor = "direct".into();
        cfg.routing.verify = "os".into();
        return Ok(cfg);
    };
    let parsed = crate::ui::main_vm::cached_models_toml(toml_text)
        .ok_or_else(|| crate::models::ModelError::Config("Could not parse models.toml".into()))?;
    let entry = parsed
        .get("providers")
        .and_then(|p| p.get(pid))
        .ok_or_else(|| {
            crate::models::ModelError::Config(format!("Unknown model provider '{pid}'"))
        })?;
    let adapter = entry
        .get("adapter")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            crate::models::ModelError::Config(format!("Provider '{pid}' is missing an adapter"))
        })?;
    let endpoint = custom_endpoint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            entry
                .get("base_url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string);
    let api_key_env = entry
        .get("api_key_env")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let credential_name = entry
        .get("credential_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let vision_max_edge = entry
        .get("vision_max_edge")
        .and_then(|v| v.as_integer())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);

    cfg.providers.insert(
        pid.to_string(),
        crate::config::ProviderConfig {
            kind: adapter.to_string(),
            model: Some(mid.to_string()),
            endpoint,
            api_key_env,
            credential_name,
            vision_max_edge,
            ..Default::default()
        },
    );
    cfg.routing.brain = pid.into();
    cfg.routing.speech = if adapter_supports_native_voice(adapter) {
        "passthrough".into()
    } else {
        "disabled".into()
    };
    cfg.routing.decide = "local".into();
    cfg.routing.motor = "direct".into();
    cfg.routing.verify = "os".into();
    Ok(cfg)
}

/// Return `true` when an adapter supports built-in bidirectional/native voice directly
/// (`speech = "passthrough"`), so local STT is not required.
pub fn adapter_supports_native_voice(adapter: &str) -> bool {
    matches!(
        adapter.trim(),
        "gemini-live" | "openai-realtime" | "qwen-omni-realtime"
    )
}

/// Return `true` when `provider_id` resolves to a provider whose adapter supports
/// built-in native voice directly.
pub fn provider_supports_native_voice(toml_text: &str, provider_id: Option<&str>) -> bool {
    let Some(pid) = provider_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(parsed) = crate::ui::main_vm::cached_models_toml(toml_text) else {
        return false;
    };
    parsed
        .get("providers")
        .and_then(|p| p.get(pid))
        .and_then(|e| e.get("adapter"))
        .and_then(|v| v.as_str())
        .is_some_and(adapter_supports_native_voice)
}

/// Return `true` when `provider_id` resolves to a local/loopback provider (no data leaves this PC).
pub fn is_local_ui_provider(
    toml_text: &str,
    provider_id: &str,
    custom_endpoint: Option<&str>,
) -> bool {
    let pid = provider_id.trim();
    if pid.is_empty() {
        return false;
    }
    if let Some(ep) = custom_endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        return crate::ui::stt_models::is_loopback_url(ep);
    }
    let Some(parsed) = crate::ui::main_vm::cached_models_toml(toml_text) else {
        return false;
    };
    let Some(entry) = parsed.get("providers").and_then(|p| p.get(pid)) else {
        return false;
    };
    if entry
        .get("hosting")
        .and_then(|v| v.as_str())
        .is_some_and(|h| h.eq_ignore_ascii_case("local"))
    {
        return true;
    }
    if entry
        .get("adapter")
        .and_then(|v| v.as_str())
        .is_some_and(|a| a.eq_ignore_ascii_case("ollama"))
    {
        return true;
    }
    entry
        .get("base_url")
        .and_then(|v| v.as_str())
        .is_some_and(crate::ui::stt_models::is_loopback_url)
}

/// Return `true` only when the selected brain stays on loopback/local AND the
/// "Voice stays on this PC" toggle is on with a validated loopback STT endpoint.
/// Used to skip the cloud-voice consent prompt for offline local setups while keeping physical consent
/// required for any hosted/cloud voice or brain route.
pub fn is_local_voice_route(
    toml_text: &str,
    provider_id: Option<&str>,
    custom_endpoint: Option<&str>,
    local_stt_endpoint_override: Option<&str>,
    voice_stays_local: bool,
) -> bool {
    if !voice_stays_local {
        return false;
    }
    let Some(pid) = provider_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if !is_local_ui_provider(toml_text, pid, custom_endpoint) {
        return false;
    }
    crate::ui::stt_models::resolve_local_stt_endpoint(local_stt_endpoint_override).is_ok()
}

/// Local-first UI routing builder that wires loopback STT (`openai-stt` on `127.0.0.1`/`localhost`)
/// only when the "Voice stays on this PC" toggle (`voice_stays_local`) is on.
/// A saved `local_stt_model` only names which model to use. Never silently falls back to cloud/BYOK STT.
pub fn app_config_for_ui_selection_with_voice(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
    custom_endpoint: Option<&str>,
    voice_stays_local: bool,
    local_stt_model: &str,
    local_stt_endpoint_override: Option<&str>,
) -> Result<crate::config::AppConfig, crate::models::ModelError> {
    let mut cfg = app_config_for_ui_selection(toml_text, provider_id, model_id, custom_endpoint)?;
    if provider_id.map(str::trim).is_none_or(str::is_empty) {
        return Ok(cfg);
    }
    if cfg.routing.brain.provider() == "disabled" {
        return Ok(cfg);
    }
    // All text brains use local in-process STT whether "Voice stays on this PC" is on or off.
    // Only opt-in Gemini Live sends raw audio to Google.
    let native_voice = provider_supports_native_voice(toml_text, provider_id);
    let wants_local_stt = voice_stays_local || !native_voice;
    if wants_local_stt {
        // Still reject any non-loopback endpoint override so local audio can never leave the PC.
        let _ = crate::ui::stt_models::resolve_local_stt_endpoint(local_stt_endpoint_override)
            .map_err(crate::models::ModelError::Config)?;
        let stt_model = crate::ui::stt_models::local_stt_model_id_for_spec(local_stt_model);
        cfg.providers.insert(
            "local_stt".into(),
            crate::config::ProviderConfig {
                kind: "local-stt".into(),
                model: Some(stt_model.to_string()),
                ..Default::default()
            },
        );
        cfg.routing.speech = "local_stt".into();
    }
    Ok(cfg)
}

/// Voice routing options bundled for [`build_models_for_ui_selection_with_voice`].
#[derive(Clone, Copy, Debug)]
pub struct UiVoiceRouteOptions<'a> {
    pub voice_stays_local: bool,
    pub local_stt_model: &'a str,
    pub local_stt_endpoint_override: Option<&'a str>,
}

/// STT is local-only: never automatically fall back to any cloud STT provider.
/// Kept as an explicit no-op during the transition so callers cannot send audio to the cloud.
pub fn attach_cloud_stt_fallback(
    _cfg: &mut crate::config::AppConfig,
    _store: &dyn crate::config::CredentialsStore,
) {
    // Intentionally empty: local STT failures must surface an error and return to Idle.
}

/// Return an actionable message when the selection leaves voice without a speech route
/// (hosted brain, "Voice stays on this PC" off, no cloud STT credential, no native voice).
/// `cfg` must already have had [`attach_cloud_stt_fallback`] applied when the toggle is off.
pub fn speech_route_notice(
    cfg: &crate::config::AppConfig,
    voice_stays_local: bool,
) -> Option<String> {
    if voice_stays_local || cfg.routing.brain.provider() == "disabled" {
        return None;
    }
    if cfg.routing.speech.provider() != "disabled" {
        return None;
    }
    Some(
        "Voice input is unavailable: no speech-to-text route is configured. Add GEMINI_API_KEY or OPENAI_API_KEY in Models, or turn on 'Voice stays on this PC' and start a local STT server."
            .into(),
    )
}

/// Build the UI voice route configuration (attaching cloud STT when the local toggle is off).
fn ui_voice_route_config(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
    custom_endpoint: Option<&str>,
    voice: UiVoiceRouteOptions<'_>,
    store: &dyn crate::config::CredentialsStore,
) -> Result<Option<crate::config::AppConfig>, crate::models::ModelError> {
    let pid = provider_id.map(str::trim).filter(|s| !s.is_empty());
    let mid = model_id.map(str::trim).filter(|s| !s.is_empty());
    if pid.is_none() || mid.is_none() {
        return Ok(None);
    }
    let mut cfg = app_config_for_ui_selection_with_voice(
        toml_text,
        pid,
        mid,
        custom_endpoint,
        voice.voice_stays_local,
        voice.local_stt_model,
        voice.local_stt_endpoint_override,
    )?;
    if !voice.voice_stays_local {
        attach_cloud_stt_fallback(&mut cfg, store);
    }
    Ok(Some(cfg))
}

/// Result of [`build_models_for_ui_selection_with_voice_checked`].
pub struct UiVoiceBuild {
    pub bundle: crate::models::ModelBundle,
    pub speech_notice: Option<String>,
}

async fn preflight_voice_start(
    config: Result<crate::config::AppConfig, crate::models::ModelError>,
) -> Result<(), crate::models::ModelError> {
    crate::models::routing::preflight_speech_endpoint(&config?).await
}

/// Bind a UI `(provider_id, model_id)` selection with local-first speech routing.
/// Fails fast when a loopback local STT endpoint is not reachable.
pub fn build_models_for_ui_selection_with_voice(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
    custom_endpoint: Option<&str>,
    voice: UiVoiceRouteOptions<'_>,
    store: &dyn crate::config::CredentialsStore,
) -> Result<crate::models::ModelBundle, crate::models::ModelError> {
    let Some(cfg) = ui_voice_route_config(
        toml_text,
        provider_id,
        model_id,
        custom_endpoint,
        voice,
        store,
    )?
    else {
        return crate::models::routing::disabled_models();
    };
    crate::models::routing::preflight_local_speech_endpoint(&cfg)?;
    crate::models::routing::build_models_for_app(&cfg, store)
}

/// Async variant used by UI flows: checks speech endpoint reachability (local or cloud)
/// before binding and reports a missing cloud STT route via `speech_notice`.
pub async fn build_models_for_ui_selection_with_voice_checked(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
    custom_endpoint: Option<&str>,
    voice: UiVoiceRouteOptions<'_>,
    store: &dyn crate::config::CredentialsStore,
) -> Result<UiVoiceBuild, crate::models::ModelError> {
    let Some(cfg) = ui_voice_route_config(
        toml_text,
        provider_id,
        model_id,
        custom_endpoint,
        voice,
        store,
    )?
    else {
        return Ok(UiVoiceBuild {
            bundle: crate::models::routing::disabled_models()?,
            speech_notice: None,
        });
    };
    crate::models::routing::preflight_speech_endpoint(&cfg).await?;
    let speech_notice = speech_route_notice(&cfg, voice.voice_stays_local);
    let bundle = crate::models::routing::build_models_for_app(&cfg, store)?;
    Ok(UiVoiceBuild {
        bundle,
        speech_notice,
    })
}

/// Return a short non-secret route tag for voice diagnostics logging.
pub(crate) fn format_voice_route_tag(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
    custom_endpoint: Option<&str>,
    voice_stays_local: bool,
    local_stt_model: &str,
) -> String {
    let Some(pid) = provider_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return "brain=disabled speech=disabled".into();
    };
    let mid = model_id.map(str::trim).unwrap_or("");
    let local_brain = is_local_ui_provider(toml_text, pid, custom_endpoint);
    let brain_scope = if local_brain { "local" } else { "hosted" };
    let stt_tag = if voice_stays_local {
        let ep = crate::ui::stt_models::resolve_local_stt_endpoint(None)
            .ok()
            .flatten()
            .unwrap_or_else(|| crate::ui::stt_models::DEFAULT_LOCAL_STT_ENDPOINT.to_string());
        format!(
            "local_stt({}@{ep})",
            crate::ui::stt_models::local_stt_model_id_for_spec(local_stt_model)
        )
    } else if provider_supports_native_voice(toml_text, Some(pid)) {
        "passthrough(realtime)".into()
    } else {
        "cloud_stt_fallback".into()
    };
    format!("brain={brain_scope}:{pid}/{mid} speech={stt_tag}")
}

fn is_voice_error_text(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    [
        "mic",
        "voice",
        "audio",
        "speech",
        "stt",
        "transcrib",
        "whisper",
        "wasapi",
        "capture device",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Bind a UI `(provider_id, model_id)` selection directly to a [`crate::models::ModelBundle`].
/// Returns `disabled_models()` when selection is `None`/empty.
/// Propagates missing credentials or invalid provider config as errors instead of falling back.
pub fn build_models_for_ui_selection(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
    custom_endpoint: Option<&str>,
    store: &dyn crate::config::CredentialsStore,
) -> Result<crate::models::ModelBundle, crate::models::ModelError> {
    let pid = provider_id.map(str::trim).filter(|s| !s.is_empty());
    let mid = model_id.map(str::trim).filter(|s| !s.is_empty());
    if pid.is_none() || mid.is_none() {
        return crate::models::routing::disabled_models();
    }
    let cfg = app_config_for_ui_selection(toml_text, pid, mid, custom_endpoint)?;
    crate::models::routing::build_models_for_app(&cfg, store)
}

/// Deterministic effects emitted when the user switches or clears the active model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSwitchEffects {
    pub new_generation: u64,
    pub route_changed: bool,
    pub cancel_in_flight: bool,
    pub stop_mic: bool,
    pub restart_mic_on_new_model: bool,
    pub active_provider: Option<String>,
    pub active_model: Option<String>,
}

/// Deterministic decision for toggling the microphone button / `Alt+Space`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicToggleDecision {
    TurnOff {
        new_generation: u64,
    },
    NeedsConsent,
    RefusedNoModel {
        message: &'static str,
    },
    TurnOn {
        new_generation: u64,
        provider_id: String,
        model_id: String,
    },
}

/// Pure-Rust, lock-safe coordinator tying global model selection, mic state,
/// in-flight request tracking, and monotonic generation guards together so
/// switching or deselecting mid-listen or mid-request can never leave stale
/// callbacks mutating UI or routing to an old provider.
#[derive(Clone, Debug, Default)]
pub struct ModelMicRouter {
    generation: u64,
    active_provider: Option<String>,
    active_model: Option<String>,
    mic_on: bool,
    in_flight_generation: Option<u64>,
}

impl ModelMicRouter {
    pub fn new(provider: Option<String>, model: Option<String>) -> Self {
        let p = provider
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let m = model
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let (active_provider, active_model) = match (p, m) {
            (Some(p), Some(m)) => (Some(p), Some(m)),
            _ => (None, None),
        };
        Self {
            generation: 0,
            active_provider,
            active_model,
            mic_on: false,
            in_flight_generation: None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn active_selection(&self) -> Option<(&str, &str)> {
        match (
            self.active_provider.as_deref(),
            self.active_model.as_deref(),
        ) {
            (Some(p), Some(m)) => Some((p, m)),
            _ => None,
        }
    }

    pub fn is_mic_on(&self) -> bool {
        self.mic_on
    }

    pub fn is_in_flight(&self) -> bool {
        self.in_flight_generation.is_some()
    }

    pub fn is_current(&self, event_generation: u64) -> bool {
        event_generation == self.generation
    }

    pub fn begin_request(&mut self) -> Option<(u64, String, String)> {
        let (p, m) = self.active_selection()?;
        let p = p.to_string();
        let m = m.to_string();
        self.generation = self.generation.wrapping_add(1);
        self.in_flight_generation = Some(self.generation);
        Some((self.generation, p, m))
    }

    pub fn finish_request(&mut self, request_generation: u64) -> bool {
        if self.in_flight_generation == Some(request_generation) {
            self.in_flight_generation = None;
            true
        } else {
            false
        }
    }

    pub fn set_selection(
        &mut self,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> ModelSwitchEffects {
        let next_p = provider
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let next_m = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (next_p, next_m) = match (next_p, next_m) {
            (Some(p), Some(m)) => (Some(p), Some(m)),
            _ => (None, None),
        };
        let route_changed = next_p != self.active_provider || next_m != self.active_model;
        let mut cancel_in_flight = false;
        let mut stop_mic = false;
        let mut restart_mic_on_new_model = false;
        if route_changed {
            self.generation = self.generation.wrapping_add(1);
            if self.in_flight_generation.take().is_some() {
                cancel_in_flight = true;
            }
            if self.mic_on {
                if next_p.is_none() {
                    self.mic_on = false;
                    stop_mic = true;
                } else {
                    restart_mic_on_new_model = true;
                }
            }
            self.active_provider = next_p;
            self.active_model = next_m;
        }
        ModelSwitchEffects {
            new_generation: self.generation,
            route_changed,
            cancel_in_flight,
            stop_mic,
            restart_mic_on_new_model,
            active_provider: self.active_provider.clone(),
            active_model: self.active_model.clone(),
        }
    }

    pub fn toggle_model(&mut self, provider: &str, model: &str) -> (bool, ModelSwitchEffects) {
        let same = self
            .active_selection()
            .is_some_and(|(p, m)| p == provider.trim() && m == model.trim());
        if same {
            (false, self.set_selection(None, None))
        } else {
            let eff = self.set_selection(Some(provider), Some(model));
            let selected = eff.active_provider.is_some() && eff.active_model.is_some();
            (selected, eff)
        }
    }

    pub fn request_mic_toggle(&mut self, consent_granted: bool) -> MicToggleDecision {
        if self.mic_on {
            self.generation = self.generation.wrapping_add(1);
            self.mic_on = false;
            return MicToggleDecision::TurnOff {
                new_generation: self.generation,
            };
        }
        let Some((p, m)) = self.active_selection() else {
            return MicToggleDecision::RefusedNoModel {
                message: crate::ui::main_vm::NO_MODEL_SELECTED_MIC_MSG,
            };
        };
        if !consent_granted {
            return MicToggleDecision::NeedsConsent;
        }
        let provider_id = p.to_string();
        let model_id = m.to_string();
        self.generation = self.generation.wrapping_add(1);
        self.mic_on = true;
        MicToggleDecision::TurnOn {
            new_generation: self.generation,
            provider_id,
            model_id,
        }
    }

    pub fn mark_mic_stopped(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.mic_on = false;
        self.in_flight_generation = None;
        self.generation
    }

    /// Clear `mic_on` only if `attempt_generation` is still current, preventing
    /// a late error from a superseded model/turn from killing an active mic session.
    pub fn mark_mic_failed(&mut self, attempt_generation: u64) -> bool {
        if self.generation == attempt_generation {
            self.mic_on = false;
            true
        } else {
            false
        }
    }
}

fn load_models_toml() -> String {
    std::fs::read_to_string("config/models.toml")
        .unwrap_or_else(|_| include_str!("../../config/models.toml").to_string())
}

fn load_recent_surface_items(data_dir: &std::path::Path) -> Vec<SurfaceRecent> {
    let Some(path) = find_latest_telemetry_action_log(data_dir) else {
        return Vec::new();
    };
    let (rows, _) = load_action_log_file(&path, 8);
    rows.into_iter()
        .take(4)
        .map(|r| {
            let calls = if r.model_calls == 0 {
                "0 calls"
            } else {
                "1 call"
            };
            SurfaceRecent {
                title: r.request.to_string(),
                meta: format!("{} · {} · {}", r.time, calls, r.source),
                zero_calls: r.model_calls == 0,
            }
        })
        .collect()
}

fn provider_meta(toml_text: &str, provider_id: &str) -> (String, String, bool) {
    let val = crate::ui::main_vm::cached_models_toml(toml_text);
    let entry = val
        .as_ref()
        .and_then(|v| v.get("providers"))
        .and_then(|p| p.get(provider_id));
    let name = entry
        .and_then(|e| e.get("display_name"))
        .and_then(|v| v.as_str())
        .unwrap_or(provider_id)
        .to_string();
    let model = entry
        .and_then(|e| e.get("default_model"))
        .and_then(|v| v.as_str())
        .unwrap_or("—")
        .to_string();
    let is_local = entry
        .and_then(|e| e.get("hosting"))
        .and_then(|v| v.as_str())
        .is_some_and(|h| h.eq_ignore_ascii_case("local"));
    (name, model, is_local)
}

fn consent_status_label(consent: Option<bool>) -> &'static str {
    match consent {
        Some(true) => "Allowed for hosted providers",
        Some(false) => "Declined — UI Automation text-only mode",
        None => "Not set yet — text-only until you consent",
    }
}

fn theme_choice_label(override_dark: Option<bool>) -> &'static str {
    match override_dark {
        None => "System (follows Windows)",
        Some(true) => "Dark (manual override)",
        Some(false) => "Light (manual override)",
    }
}

fn key_status_cache() -> &'static Mutex<std::collections::HashMap<String, bool>> {
    static CACHE: std::sync::OnceLock<Mutex<std::collections::HashMap<String, bool>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn cached_has_provider_key(store: &CredManStore, cred_name: &str) -> bool {
    if let Some(hit) = key_status_cache()
        .lock()
        .ok()
        .and_then(|g| g.get(cred_name).copied())
    {
        return hit;
    }
    let present = has_provider_key(store, cred_name);
    if let Ok(mut g) = key_status_cache().lock() {
        g.insert(cred_name.to_owned(), present);
    }
    present
}

fn invalidate_key_status_cache(cred_name: &str) {
    if let Ok(mut g) = key_status_cache().lock() {
        g.remove(cred_name);
    }
}

fn build_provider_rows_unified(
    toml_text: &str,
    active_provider: Option<&str>,
    active_model: Option<&str>,
    codex_signed_in: bool,
    codex_status: &str,
    siwc_models: &[(String, String)],
) -> Vec<super::ProviderRow> {
    let store = CredManStore::default();
    crate::ui::main_vm::build_unified_provider_rows(
        toml_text,
        active_provider,
        active_model,
        |cred_name| cached_has_provider_key(&store, cred_name),
        codex_signed_in,
        codex_status,
        siwc_models,
    )
}

fn build_provider_rows(toml_text: &str, active_id: &str) -> Vec<super::ProviderRow> {
    let default_model = if active_id.trim().is_empty() {
        None
    } else {
        let (_, m, _) = provider_meta(toml_text, active_id);
        (!m.trim().is_empty() && m != "—").then_some(m)
    };
    let active_p = (!active_id.trim().is_empty()).then_some(active_id);
    build_provider_rows_unified(
        toml_text,
        active_p,
        default_model.as_deref(),
        false,
        "",
        &[],
    )
}

fn filter_activity_rows(rows: &[super::ActivityRow], filter: &str) -> Vec<super::ActivityRow> {
    rows.iter()
        .filter(|r| match filter {
            "Allowed" => !r.is_blocked,
            "Blocked" => r.is_blocked,
            "ZeroCalls" => r.model_calls == 0,
            _ => true,
        })
        .cloned()
        .collect()
}

fn build_setup_provider_rows(
    toml_text: &str,
    local_detected: &[(&str, &str)],
) -> Vec<super::SetupProviderRow> {
    let store = CredManStore::default();
    let mut rows = load_providers_from_toml(toml_text, "");
    rows.retain(|p| p.id.as_str() != "chatgpt_siwc" && p.id.as_str() != "chatgpt");
    let mut out = Vec::with_capacity(rows.len());
    for p in rows {
        let id = p.id.to_string();
        let is_local = p.is_local;
        let detected = is_local
            && local_detected.iter().any(|(n, _)| {
                (id == "ollama" && n.eq_ignore_ascii_case("Ollama"))
                    || (id == "lm_studio" && n.eq_ignore_ascii_case("LM Studio"))
            });
        let key_configured = if is_local {
            false
        } else {
            provider_base_url(toml_text, &id)
                .and_then(|(_, c)| c)
                .is_some_and(|c| has_provider_key(&store, &c))
        };
        let free_tier = matches!(
            id.as_str(),
            "gemini" | "gemini_live" | "openrouter" | "groq" | "cloudflare" | "nvidia_nim"
        );
        let recommended = id == "gemini";
        let group = if id == "gemini" || id == "gemini_live" {
            "recommended"
        } else if is_local {
            "local"
        } else {
            "other"
        };
        let note = match id.as_str() {
            "gemini" => "Default pick · Free tier · Fast vision & planning".to_string(),
            "gemini_live" => "Realtime voice & video · Shares GEMINI_API_KEY".to_string(),
            "ollama" if detected => {
                "Detected locally on 127.0.0.1:11434 · Fully private".to_string()
            }
            "lm_studio" if detected => {
                "Detected locally on 127.0.0.1:1234 · Fully private".to_string()
            }
            "ollama" | "lm_studio" => "Runs offline on this PC · No API key needed".to_string(),
            _ if p.default_model.as_str() != "—" => {
                format!("Default: {}", p.default_model)
            }
            _ => p.data_note.to_string(),
        };
        out.push(super::SetupProviderRow {
            id: id.into(),
            name: p.name,
            default_model: p.default_model,
            is_local,
            recommended,
            free_tier,
            key_configured,
            detected,
            group: group.into(),
            note: note.into(),
        });
    }
    out.sort_by_key(|r| match r.id.as_str() {
        "gemini" => 0,
        "gemini_live" => 1,
        "ollama" => 2,
        "lm_studio" => 3,
        "openrouter" => 4,
        "groq" => 5,
        "nvidia_nim" => 6,
        "openai" => 7,
        "anthropic" => 8,
        "deepseek" => 9,
        "cloudflare" => 10,
        _ => 11,
    });
    out
}

fn build_setup_model_rows(
    toml_text: &str,
    provider_id: &str,
    selected_model: &str,
) -> Vec<super::SetupModelRow> {
    let options = crate::ui::main_vm::load_provider_models_from_toml(toml_text, provider_id);
    options
        .into_iter()
        .map(|o| {
            let selected = if selected_model.is_empty() {
                o.recommended
            } else {
                o.id == selected_model
            };
            super::SetupModelRow {
                id: o.id.into(),
                recommended: o.recommended,
                vision: o.vision,
                free: o.free,
                note: o.note.into(),
                selected,
            }
        })
        .collect()
}

fn build_setup_decider_rows(active_id: &str) -> Vec<super::SetupDeciderRow> {
    let defs = [
        ("local", "Built-in Local (Offline)", "Default · Free"),
        (
            "gemini_decision",
            "Google Gemini Decision",
            "Free · GEMINI_API_KEY",
        ),
        ("ollama", "Ollama Decision (Local)", "Local"),
        ("jev", "TypeSafe JEV (Direct)", "Free"),
        ("disabled", "Disabled", "Rules only"),
    ];
    defs.into_iter()
        .map(|(id, name, badge)| super::SetupDeciderRow {
            id: id.into(),
            name: name.into(),
            badge: badge.into(),
            selected: id == active_id,
        })
        .collect()
}

#[derive(Clone, Default)]
struct SiwcCancelState {
    inner: Arc<Mutex<(u64, Option<Arc<tokio::sync::Notify>>)>>,
}

impl SiwcCancelState {
    fn begin(&self) -> (u64, Arc<tokio::sync::Notify>) {
        let notify = Arc::new(tokio::sync::Notify::new());
        let mut g = self.inner.lock().unwrap();
        if let Some(prev) = g.1.take() {
            prev.notify_waiters();
        }
        g.0 = g.0.wrapping_add(1);
        g.1 = Some(notify.clone());
        (g.0, notify)
    }

    fn cancel(&self) {
        let mut g = self.inner.lock().unwrap();
        g.0 = g.0.wrapping_add(1);
        if let Some(prev) = g.1.take() {
            prev.notify_waiters();
        }
    }

    fn is_current(&self, epoch: u64) -> bool {
        self.inner.lock().unwrap().0 == epoch
    }

    fn clear_if_current(&self, epoch: u64) {
        let mut g = self.inner.lock().unwrap();
        if g.0 == epoch {
            g.1 = None;
        }
    }
}

/// Shared off-UI-thread Codex CLI sign-in flow for all three CodexOAuth buttons
/// (setup wizard, main account card, and Codex CLI row).
/// Never invokes `siwc_auth` or reads `auth.json` / tokens.
/// Opens the branded success page ONLY when `codex login` ran and `codex login status` succeeded.
#[allow(clippy::too_many_arguments)]
fn spawn_codex_cli_sign_in(
    cancel: SiwcCancelState,
    pr: Arc<Mutex<UiPreferences>>,
    pp: PathBuf,
    ap: Arc<Mutex<String>>,
    sw_w: Option<slint::Weak<SetupWizardWindow>>,
    ui_w: slint::Weak<MainWindow>,
    #[cfg(windows)] _surf: Option<super::surface_win32::SurfaceHandle>,
) {
    let (epoch, _notify) = cancel.begin();
    let cancel_chk = cancel.clone();
    let _ = (ap, pr, pp);
    if let Some(ref sw_weak) = sw_w
        && let Some(w) = sw_weak.upgrade()
    {
        w.set_siwc_busy(true);
        w.set_siwc_is_error(false);
        w.set_siwc_status_text("Starting Sign in with ChatGPT (official SIWC)…".into());
    }
    if let Some(u) = ui_w.upgrade() {
        u.set_siwc_busy(true);
        u.set_siwc_is_error(false);
        u.set_siwc_status_text("Starting Sign in with ChatGPT (official SIWC)…".into());
    }
    thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let outcome = match rt {
            Ok(rt) => rt.block_on(async {
                let auth = crate::models::siwc_auth::SiwcAuthManager::production();
                let (listener, pending, authorize_url) = auth.start_sign_in(None).await?;
                let _ = open_url_in_default_browser(&authorize_url);
                auth.complete_sign_in(listener, &pending, Duration::from_secs(300))
                    .await
            }),
            Err(e) => Err(crate::models::siwc_auth::SiwcError::Callback(e.to_string())),
        };
        cancel_chk.clear_if_current(epoch);
        let _ = slint::invoke_from_event_loop(move || {
            if !cancel_chk.is_current(epoch) {
                return;
            }
            match outcome {
                Ok(summary) => {
                    let email_display = if summary.email.trim().is_empty() {
                        "ChatGPT".to_string()
                    } else {
                        summary.email.clone()
                    };
                    let msg =
                        format!("Signed in as {email_display}. Paid ChatGPT Plus/Pro plan active.");
                    if let Some(ref sw_weak) = sw_w
                        && let Some(w) = sw_weak.upgrade()
                    {
                        w.set_siwc_busy(false);
                        w.set_siwc_connected(summary.connected);
                        w.set_siwc_account_label(email_display.clone().into());
                        w.set_siwc_is_error(false);
                        w.set_siwc_status_text(msg.clone().into());
                        w.set_used_chatgpt_path(summary.connected);
                    }
                    if let Some(u) = ui_w.upgrade() {
                        u.set_siwc_busy(false);
                        u.set_siwc_connected(summary.connected);
                        u.set_siwc_account_label(email_display.into());
                        u.set_siwc_is_error(false);
                        u.set_siwc_status_text(msg.into());
                    }
                }
                Err(err) => {
                    let msg = match err {
                        crate::models::siwc_auth::SiwcError::MissingDirectScope => {
                            "ChatGPT Plus/Pro scope missing (chatgpt.tokens.use.direct). Switch to a Free API key provider instead.".to_string()
                        }
                        other => format!(
                            "Sign in with ChatGPT unavailable: {other}. You can use a Free API key provider instead."
                        ),
                    };
                    if let Some(ref sw_weak) = sw_w
                        && let Some(w) = sw_weak.upgrade()
                    {
                        w.set_siwc_busy(false);
                        w.set_siwc_connected(false);
                        w.set_siwc_is_error(true);
                        w.set_siwc_status_text(msg.clone().into());
                    }
                    if let Some(u) = ui_w.upgrade() {
                        u.set_siwc_busy(false);
                        u.set_siwc_connected(false);
                        u.set_siwc_is_error(true);
                        u.set_siwc_status_text(msg.into());
                    }
                }
            }
        });
    });
}

#[cfg(windows)]
fn cursor_screen_pos() -> Option<(i32, i32)> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

#[cfg(not(windows))]
fn cursor_screen_pos() -> Option<(i32, i32)> {
    None
}

#[allow(clippy::too_many_arguments)]
fn spawn_setup_wizard(
    initial_dark: bool,
    toml_text: String,
    prefs: Arc<Mutex<UiPreferences>>,
    prefs_path: PathBuf,
    ui_w: slint::Weak<MainWindow>,
    active_provider_id: Arc<Mutex<String>>,
    has_provider_ready: Arc<AtomicBool>,
    siwc_auth: Arc<crate::models::siwc_auth::SiwcAuthManager>,
    siwc_cancel: SiwcCancelState,
    #[cfg(windows)] surf_h: Option<super::surface_win32::SurfaceHandle>,
) -> Result<SetupWizardWindow, slint::PlatformError> {
    let sw = SetupWizardWindow::new()?;
    sw.set_dark_mode(initial_dark);
    let reduce_motion = prefs.lock().unwrap().reduce_motion;
    sw.set_reduce_motion(reduce_motion);

    let local: Vec<(&'static str, &'static str)> = Vec::new();
    sw.set_local_detected("Checking local Ollama & LM Studio…".into());

    let setup_providers = build_setup_provider_rows(&toml_text, &local);
    sw.set_providers(ModelRc::new(VecModel::from(setup_providers)));

    let init_decider = {
        let d = prefs.lock().unwrap().decider_provider.clone();
        if d.is_empty() { "local".to_string() } else { d }
    };
    let init_decider_name =
        crate::ui::main_vm::load_decider_providers_from_toml(&toml_text, &init_decider)
            .into_iter()
            .find(|d| d.id == init_decider.as_str())
            .map(|d| d.name.to_string())
            .unwrap_or_else(|| "Built-in Local (Offline)".into());
    sw.set_selected_decider_id(init_decider.as_str().into());
    sw.set_selected_decider_name(init_decider_name.into());
    sw.set_decider_options(ModelRc::new(VecModel::from(build_setup_decider_rows(
        &init_decider,
    ))));

    let init_launch = crate::ui::launch_at_login::is_enabled();
    sw.set_launch_at_login(init_launch);

    let init_consent = prefs.lock().unwrap().hosted_screenshot_consent;
    if let Some(allow) = init_consent {
        sw.set_screenshot_decided(true);
        sw.set_screenshot_allowed(allow);
        sw.set_consent_notice(
            if allow {
                "Screenshots allowed for hosted provider."
            } else {
                screenshot_decline_notice()
            }
            .into(),
        );
    }

    // Populate initial SIWC summary cleanly
    {
        let summary = siwc_auth.account_summary();
        sw.set_siwc_connected(summary.connected);
        sw.set_siwc_account_label(summary.label.into());
        if summary.connected {
            sw.set_siwc_status_text("Signed in via OpenAI (no API key needed).".into());
        }
    }

    // Async SIWC status detection (zero blocking on UI thread)
    {
        let sw_w = sw.as_weak();
        let ui_c = ui_w.clone();
        thread::spawn(move || {
            let summary = crate::models::siwc_auth::SiwcAuthManager::production().account_summary();
            let txt = if summary.connected {
                "Signed in with ChatGPT Plus/Pro (SIWC)."
            } else {
                "Not signed in. Paid ChatGPT Plus/Pro plan required."
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = sw_w.upgrade() {
                    w.set_codex_usable(summary.connected);
                    w.set_codex_status_text(txt.into());
                }
                if let Some(u) = ui_c.upgrade() {
                    u.set_codex_usable(summary.connected);
                    u.set_codex_can_sign_in(!summary.connected);
                    u.set_codex_status_text(txt.into());
                }
            });
        });
    }

    type DragOrigin = Option<(i32, i32, i32, i32)>;
    // Smooth frameless dragging via screen-space cursor delta
    let drag_state: Arc<Mutex<DragOrigin>> = Arc::new(Mutex::new(None));
    {
        let ds = drag_state.clone();
        let sw_w = sw.as_weak();
        sw.on_drag_start(move || {
            if let (Some((cx, cy)), Some(w)) = (cursor_screen_pos(), sw_w.upgrade()) {
                let pos = w.window().position();
                *ds.lock().unwrap() = Some((cx, cy, pos.x, pos.y));
            }
        });
    }
    {
        let ds = drag_state;
        let sw_w = sw.as_weak();
        sw.on_drag_move(move || {
            if let (Some((cx, cy)), Some((sx, sy, wx, wy)), Some(w)) =
                (cursor_screen_pos(), *ds.lock().unwrap(), sw_w.upgrade())
            {
                w.window()
                    .set_position(slint::PhysicalPosition::new(wx + (cx - sx), wy + (cy - sy)));
            }
        });
    }

    let sc = Arc::new(Mutex::new(SetupWizardController::default()));
    let picked_id = Arc::new(Mutex::new(String::new()));
    let local_cache: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    // Probe localhost Ollama / LM Studio off the UI thread so Setup opens immediately.
    {
        let sw_l = sw.as_weak();
        let toml_l = toml_text.clone();
        let cache_l = local_cache.clone();
        thread::spawn(move || {
            let detected = detect_local_endpoints();
            let text = if detected.is_empty() {
                "No Ollama (11434) or LM Studio (1234) detected right now. Start one locally, then click Test.".to_string()
            } else {
                let names: Vec<String> = detected
                    .iter()
                    .map(|(n, a)| format!("{n} at {a}"))
                    .collect();
                format!("Detected: {}", names.join(", "))
            };
            {
                let mut g = cache_l.lock().unwrap();
                *g = detected
                    .iter()
                    .map(|(n, a)| (n.to_string(), a.to_string()))
                    .collect();
            }
            let setup_rows = build_setup_provider_rows(&toml_l, &detected);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = sw_l.upgrade() {
                    w.set_local_detected(text.into());
                    w.set_providers(ModelRc::new(VecModel::from(setup_rows)));
                }
            });
        });
    }

    // Pre-select current provider only if a key is already configured or user picked local earlier
    {
        let cur_id = active_provider_id.lock().unwrap().clone();
        let (pname, pmodel, plocal) = provider_meta(&toml_text, &cur_id);
        let cur_saved = if !plocal && cur_id != "chatgpt_siwc" {
            let store = CredManStore::default();
            provider_base_url(&toml_text, &cur_id)
                .and_then(|(_, c)| c)
                .is_some_and(|c| has_provider_key(&store, &c))
        } else {
            false
        };
        if cur_saved {
            *picked_id.lock().unwrap() = cur_id.clone();
            let chosen_model = prefs
                .lock()
                .unwrap()
                .active_model
                .clone()
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| pmodel.clone());
            sw.set_selected_provider_id(cur_id.as_str().into());
            sw.set_selected_provider(pname.into());
            sw.set_selected_provider_is_local(plocal);
            sw.set_selected_provider_key_saved(true);
            sw.set_selected_model(chosen_model.as_str().into());
            sw.set_provider_models(ModelRc::new(VecModel::from(build_setup_model_rows(
                &toml_text,
                &cur_id,
                &chosen_model,
            ))));
            sw.set_key_status("Key already saved in Windows Credential Manager.".into());
            sw.set_key_status_is_ok(true);
        }
    }

    // CodexOAuth Sign in / Cancel / Dismiss from Setup Wizard (Codex CLI path)
    {
        let cancel_in = siwc_cancel.clone();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ap = active_provider_id.clone();
        let sw_w = sw.as_weak();
        let ui_c = ui_w.clone();
        #[cfg(windows)]
        let surf_siwc_sw = surf_h.clone();
        sw.on_siwc_sign_in(move || {
            spawn_codex_cli_sign_in(
                cancel_in.clone(),
                pr.clone(),
                pp.clone(),
                ap.clone(),
                Some(sw_w.clone()),
                ui_c.clone(),
                #[cfg(windows)]
                surf_siwc_sw.clone(),
            );
        });
    }
    {
        let cancel_c = siwc_cancel;
        let sw_w = sw.as_weak();
        let ui_c = ui_w.clone();
        sw.on_siwc_cancel_sign_in(move || {
            cancel_c.cancel();
            if let Some(w) = sw_w.upgrade() {
                w.set_siwc_busy(false);
                w.set_siwc_is_error(false);
                w.set_siwc_status_text(
                    "Sign-in cancelled. Pick ChatGPT again or use an API key.".into(),
                );
            }
            if let Some(u) = ui_c.upgrade() {
                u.set_siwc_busy(false);
                u.set_siwc_is_error(false);
                u.set_siwc_status_text("Sign-in cancelled.".into());
            }
        });
    }
    {
        let sw_w = sw.as_weak();
        sw.on_siwc_dismiss_error(move || {
            if let Some(w) = sw_w.upgrade() {
                w.set_siwc_is_error(false);
                w.set_siwc_status_text("Sign in through your browser. No API key needed.".into());
            }
        });
    }
    {
        let sw_w = sw.as_weak();
        let auth_rst = siwc_auth.clone();
        let ui_rst = ui_w.clone();
        sw.on_siwc_reset_registration(move || {
            let msg = match auth_rst.clear_pending_registration() {
                Ok(true) => "Saved pending registration cleared. Next sign-in will start fresh.",
                Ok(false) => "No pending registration was saved. Ready for a fresh sign-in.",
                Err(_) => "Could not clear pending registration.",
            };
            if let Some(w) = sw_w.upgrade() {
                w.set_siwc_is_error(false);
                w.set_siwc_status_text(msg.into());
            }
            if let Some(u) = ui_rst.upgrade() {
                u.set_siwc_is_error(false);
                u.set_siwc_status_text(msg.into());
            }
        });
    }
    {
        let sw_w = sw.as_weak();
        let ui_c = ui_w.clone();
        sw.on_check_codex_plan(move || {
            let w = sw_w.clone();
            let u = ui_c.clone();
            thread::spawn(move || {
                let summary =
                    crate::models::siwc_auth::SiwcAuthManager::production().account_summary();
                let txt = if summary.connected {
                    "Signed in with ChatGPT Plus/Pro (SIWC)."
                } else {
                    "Not signed in. Paid ChatGPT Plus/Pro plan required (or pick a Free API key)."
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(sw) = w.upgrade() {
                        sw.set_codex_usable(summary.connected);
                        sw.set_codex_status_text(txt.into());
                    }
                    if let Some(ui) = u.upgrade() {
                        ui.set_codex_usable(summary.connected);
                        ui.set_codex_can_sign_in(!summary.connected);
                        ui.set_codex_status_text(txt.into());
                    }
                });
            });
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ap = active_provider_id.clone();
        let sw_w = sw.as_weak();
        let ui_c = ui_w.clone();
        #[cfg(windows)]
        let surf_cx = surf_h.clone();
        sw.on_use_codex_plan(move || {
            *ap.lock().unwrap() = "chatgpt_siwc".into();
            {
                let mut p = pr.lock().unwrap();
                p.select_model("chatgpt_siwc", DEFAULT_CHATGPT_MODEL);
                let _ = p.save_to(&pp);
            }
            if let Some(w) = sw_w.upgrade() {
                w.set_selected_provider_id("chatgpt_siwc".into());
                w.set_selected_provider("ChatGPT Plan (SIWC)".into());
                w.set_selected_provider_is_local(false);
                w.set_selected_model(DEFAULT_CHATGPT_MODEL.into());
                w.set_used_chatgpt_path(true);
            }
            if let Some(u) = ui_c.upgrade() {
                u.set_use_chatgpt_plan(true);
                u.set_active_provider_id("chatgpt_siwc".into());
                u.set_active_provider("ChatGPT Plan (SIWC)".into());
                u.set_active_model(DEFAULT_CHATGPT_MODEL.into());
                u.set_active_is_local(false);
                u.set_mic_error_message("".into());
            }
            #[cfg(windows)]
            if let Some(ref s) = surf_cx {
                s.set_model(DEFAULT_CHATGPT_MODEL, false);
            }
        });
    }

    // Progressive Step 2: pick provider -> unlocks API key section + Model selector!
    {
        let sw_w = sw.as_weak();
        let sc_p = sc;
        let pid_p = picked_id.clone();
        let toml_p = toml_text.clone();
        let pr_p = prefs.clone();
        let pp_p = prefs_path.clone();
        let ap_p = active_provider_id.clone();
        let ui_p = ui_w.clone();
        #[cfg(windows)]
        let surf_p = surf_h.clone();
        sw.on_pick_provider(move |id, is_local| {
            let id_s = id.to_string();
            sc_p.lock().unwrap().pick_provider(&id_s, is_local);
            *pid_p.lock().unwrap() = id_s.clone();
            *ap_p.lock().unwrap() = id_s.clone();
            let (pname, pmodel, plocal) = provider_meta(&toml_p, &id_s);
            let default_model = reconcile_provider_and_model(&toml_p, &id_s, None, None);
            let display_model = if default_model.is_empty() {
                pmodel
            } else {
                default_model.clone()
            };
            {
                let mut p = pr_p.lock().unwrap();
                if default_model.is_empty() {
                    p.clear_selection();
                } else {
                    p.select_model(&id_s, &default_model);
                }
                let _ = p.save_to(&pp_p);
            }
            let key_saved = if plocal {
                false
            } else {
                let store = CredManStore::default();
                provider_base_url(&toml_p, &id_s)
                    .and_then(|(_, c)| c)
                    .is_some_and(|c| has_provider_key(&store, &c))
            };
            let key_note = if id_s == "gemini_live" {
                if key_saved {
                    "Shares GEMINI_API_KEY with Google Gemini — already saved and ready."
                } else {
                    "Shares GEMINI_API_KEY with Google Gemini (paste once to unlock both)."
                }
            } else {
                ""
            };
            if let Some(ui) = ui_p.upgrade() {
                ui.set_active_provider_id(id_s.as_str().into());
                ui.set_active_provider(pname.as_str().into());
                ui.set_active_model(display_model.as_str().into());
                ui.set_active_is_local(plocal);
                ui.set_providers(ModelRc::new(VecModel::from(build_provider_rows(
                    &toml_p, &id_s,
                ))));
            }
            #[cfg(windows)]
            if let Some(ref s) = surf_p {
                s.set_model(display_model.clone(), plocal);
            }
            if let Some(w) = sw_w.upgrade() {
                w.set_selected_provider_id(id_s.as_str().into());
                w.set_selected_provider(pname.into());
                w.set_selected_provider_is_local(plocal);
                w.set_selected_provider_key_saved(key_saved);
                w.set_selected_provider_key_note(key_note.into());
                w.set_key_status(
                    if key_saved {
                        "Key already saved in Windows Credential Manager."
                    } else {
                        "Stored encrypted in Windows Credential Manager."
                    }
                    .into(),
                );
                w.set_key_status_is_ok(key_saved);
                w.set_key_status_is_error(false);
                w.set_test_result("".into());
                w.set_test_ok(false);
                w.set_selected_model(default_model.as_str().into());
                w.set_provider_models(ModelRc::new(VecModel::from(build_setup_model_rows(
                    &toml_p,
                    &id_s,
                    &default_model,
                ))));
            }
        });
    }

    // Pick model from unlocked Model section
    {
        let sw_w = sw.as_weak();
        let pid_m = picked_id.clone();
        let toml_m = toml_text.clone();
        let pr_m = prefs.clone();
        let pp_m = prefs_path.clone();
        let ui_m = ui_w.clone();
        #[cfg(windows)]
        let surf_m = surf_h.clone();
        sw.on_pick_model(move |model_id| {
            let model_s = model_id.to_string();
            let pid = pid_m.lock().unwrap().clone();
            {
                let mut p = pr_m.lock().unwrap();
                p.select_model(&pid, &model_s);
                let _ = p.save_to(&pp_m);
            }
            if let Some(w) = sw_w.upgrade() {
                w.set_selected_model(model_s.as_str().into());
                w.set_provider_models(ModelRc::new(VecModel::from(build_setup_model_rows(
                    &toml_m, &pid, &model_s,
                ))));
            }
            if let Some(u) = ui_m.upgrade() {
                u.set_active_model(model_s.as_str().into());
            }
            #[cfg(windows)]
            if let Some(ref s) = surf_m {
                let (_, _, plocal) = provider_meta(&toml_m, &pid);
                s.set_model(model_s, plocal);
            }
        });
    }

    // Save API key off UI thread
    {
        let sw_w = sw.as_weak();
        let pid_k = picked_id.clone();
        let toml_k = toml_text.clone();
        let ui_k = ui_w.clone();
        let hpr_k = has_provider_ready.clone();
        let loc_k = local_cache;
        sw.on_save_key(move |raw| {
            let raw_s = raw.to_string();
            let pid = pid_k.lock().unwrap().clone();
            if pid.is_empty() {
                return;
            }
            let tc = toml_k.clone();
            let w = sw_w.clone();
            let ui_k = ui_k.clone();
            let hpr_k = hpr_k.clone();
            let loc_k = loc_k.clone();
            thread::spawn(move || {
                let cred_name = provider_base_url(&tc, &pid)
                    .and_then(|(_, c)| c)
                    .unwrap_or_else(|| format!("{}_API_KEY", pid.to_ascii_uppercase()));
                let store = CredManStore::default();
                let (msg, is_ok, is_err) = match save_provider_key(&store, &pid, &cred_name, &raw_s)
                {
                    KeyOpResult::Saved { masked, .. } => {
                        invalidate_key_status_cache(&cred_name);
                        (format!("Saved: {masked}"), true, false)
                    }
                    KeyOpResult::Rejected(r) => (r.to_string(), false, true),
                    KeyOpResult::Failed(e) => (e, false, true),
                    KeyOpResult::Removed { .. } => ("Removed".into(), false, false),
                };
                let loc_snap = loc_k.lock().unwrap().clone();
                let loc_refs: Vec<(&str, &str)> = loc_snap
                    .iter()
                    .map(|(n, a)| (n.as_str(), a.as_str()))
                    .collect();
                let setup_rows = build_setup_provider_rows(&tc, &loc_refs);
                let ready = {
                    let probe = build_provider_rows(&tc, &pid);
                    probe.iter().any(|p| p.key_configured || p.is_local)
                };
                hpr_k.store(ready, Ordering::Release);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = w.upgrade() {
                        w.set_key_status(msg.into());
                        w.set_key_status_is_ok(is_ok);
                        w.set_key_status_is_error(is_err);
                        if is_ok {
                            w.set_selected_provider_key_saved(true);
                        }
                        w.set_providers(ModelRc::new(VecModel::from(setup_rows)));
                    }
                    if let Some(ui) = ui_k.upgrade() {
                        let rows = build_provider_rows(&tc, &pid);
                        ui.set_providers(ModelRc::new(VecModel::from(rows)));
                        ui.set_needs_setup(!ready);
                    }
                });
            });
        });
    }

    // Test connection off UI thread
    {
        let sw_w = sw.as_weak();
        let pid_t = picked_id;
        let toml_sw = toml_text.clone();
        sw.on_test_connection(move || {
            let pid = pid_t.lock().unwrap().clone();
            if pid.is_empty() {
                return;
            }
            if let Some(w) = sw_w.upgrade() {
                w.set_test_busy(true);
                w.set_test_result("Testing connection…".into());
            }
            let tc = toml_sw.clone();
            let w = sw_w.clone();
            thread::spawn(move || {
                let (msg, ok) = match test_provider_http(&pid, &tc) {
                    Ok(ok) => (ok, true),
                    Err(e) => (e, false),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = w.upgrade() {
                        w.set_test_busy(false);
                        w.set_test_ok(ok);
                        w.set_test_result(msg.into());
                    }
                });
            });
        });
    }

    // Essentials: hosted screenshot consent
    {
        let sw_w = sw.as_weak();
        let pr_c = prefs.clone();
        let pp_c = prefs_path.clone();
        let ui_c = ui_w.clone();
        sw.on_set_screenshot_consent(move |allow| {
            set_hosted_screenshot_consent(Some(allow));
            {
                let mut p = pr_c.lock().unwrap();
                p.hosted_screenshot_consent = Some(allow);
                let _ = p.save_to(&pp_c);
            }
            if let Some(ui) = ui_c.upgrade() {
                ui.set_screenshot_consent_label(consent_status_label(Some(allow)).into());
            }
            if let Some(w) = sw_w.upgrade() {
                w.set_screenshot_decided(true);
                w.set_screenshot_allowed(allow);
                w.set_consent_notice(
                    if allow {
                        "Screenshots allowed for hosted provider."
                    } else {
                        screenshot_decline_notice()
                    }
                    .into(),
                );
            }
        });
    }

    // Essentials: Launch at login toggle
    {
        let sw_w = sw.as_weak();
        let pr_l = prefs.clone();
        let pp_l = prefs_path.clone();
        let ui_l = ui_w.clone();
        sw.on_toggle_launch_at_login(move |target| {
            match crate::ui::launch_at_login::set_enabled(target) {
                Ok(()) => {
                    let mut p = pr_l.lock().unwrap();
                    p.launch_at_login = target;
                    let _ = p.save_to(&pp_l);
                    if let Some(u) = ui_l.upgrade() {
                        u.set_launch_at_login(target);
                    }
                }
                Err(_) => {
                    if let Some(w) = sw_w.upgrade() {
                        w.set_launch_at_login(!target);
                    }
                    if let Some(u) = ui_l.upgrade() {
                        u.set_launch_at_login(!target);
                    }
                }
            }
        });
    }

    // Essentials: Optional decision / helper model picker
    {
        let sw_w = sw.as_weak();
        let pr_d = prefs.clone();
        let pp_d = prefs_path.clone();
        let toml_d = toml_text;
        let ui_d = ui_w;
        sw.on_pick_decider(move |id| {
            let id_s = id.to_string();
            let list = crate::ui::main_vm::load_decider_providers_from_toml(&toml_d, &id_s);
            let picked = list.iter().find(|d| d.id == id_s.as_str()).cloned();
            let (name, def_model, def_url) = picked
                .map(|d| {
                    (
                        d.name.to_string(),
                        d.default_model.to_string(),
                        d.base_url.to_string(),
                    )
                })
                .unwrap_or_else(|| (id_s.clone(), String::new(), String::new()));
            {
                let mut p = pr_d.lock().unwrap();
                p.decider_provider = id_s.clone();
                if !def_model.is_empty() {
                    p.decider_model = def_model.clone();
                }
                p.decider_endpoint = def_url.clone();
                let _ = p.save_to(&pp_d);
            }
            if let Some(w) = sw_w.upgrade() {
                w.set_selected_decider_id(id_s.as_str().into());
                w.set_selected_decider_name(name.as_str().into());
                w.set_decider_options(ModelRc::new(VecModel::from(build_setup_decider_rows(
                    &id_s,
                ))));
            }
            if let Some(u) = ui_d.upgrade() {
                u.set_decider_provider_id(id_s.as_str().into());
                u.set_decider_provider_name(name.as_str().into());
                u.set_decider_model(def_model.as_str().into());
                u.set_decider_endpoint(def_url.as_str().into());
                u.set_decider_providers(ModelRc::new(VecModel::from(list)));
            }
        });
    }

    // Ready: optional safe preview (zero inputs sent)
    {
        let sw_w = sw.as_weak();
        sw.on_run_dry_run(move || {
            let fg = read_foreground_window_summary();
            if let Some(w) = sw_w.upgrade() {
                w.set_dry_run_action(format!("Would observe & plan for \"{fg}\"").into());
                w.set_dry_run_target(fg.into());
            }
        });
    }

    // Footer Skip / Close setup & Finish
    {
        let sw_w = sw.as_weak();
        let pr_s = prefs.clone();
        let pp_s = prefs_path.clone();
        sw.on_skip_setup(move || {
            let mut p = pr_s.lock().unwrap();
            p.setup_skipped = true;
            let _ = p.save_to(&pp_s);
            drop(p);
            if let Some(w) = sw_w.upgrade() {
                let _ = w.hide();
            }
        });
    }
    {
        let sw_w = sw.as_weak();
        let pr_f = prefs;
        let pp_f = prefs_path;
        sw.on_finish_setup(move || {
            let mut p = pr_f.lock().unwrap();
            p.setup_completed = true;
            p.setup_skipped = false;
            let _ = p.save_to(&pp_f);
            drop(p);
            if let Some(w) = sw_w.upgrade() {
                let _ = w.hide();
            }
        });
    }

    let _ = sw.show();
    Ok(sw)
}

/// Launch the real Aries desktop app (`surface_win32` Orb/Pill/Panel, `MainWindow`,
/// `ConfirmPromptWindow`, first-run `SetupWizardWindow`, tray, global hotkeys, and physical-input hooks)
/// connected to the single in-process `Host` control plane.
pub fn launch_desktop_ui(
    host: Arc<dyn crate::host::Host>,
    overlay_bridge: crate::host::UiOverlayBridge,
    runtime_handle: tokio::runtime::Handle,
    startup_voice_notice: Option<String>,
    #[cfg(windows)] mut ui_instance_guard: UiInstanceGuard,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let trace = std::env::var_os("ARIES_UI_TRACE").is_some();
    let tlog = |msg: &str| {
        if trace {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "[aries-ui] {msg}");
            let _ = std::io::stderr().flush();
        }
    };
    tlog("launch_desktop_ui start");
    let overlay_bridge = Arc::new(overlay_bridge);
    let prefs_path = UiPreferences::default_path();
    let prefs = Arc::new(Mutex::new(UiPreferences::load_from(&prefs_path)));
    let data_dir = prefs_path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    // Apply persisted hosted-screenshot consent and interrupt preferences immediately.
    {
        let p = prefs.lock().unwrap();
        set_hosted_screenshot_consent(p.hosted_screenshot_consent);
        crate::control::physical_gate::set_pause_settings(p.mouse_pauses, p.keyboard_pauses);
    }

    let initial_full = load_authorized_mode() == PermissionMode::Full;
    set_full_mode_indicator(initial_full);
    // Default to sleek jet-black dark mode matching the Pill bar (Light stays toggleable).
    let initial_dark = prefs.lock().unwrap().dark_mode_override.unwrap_or(true);

    let stop_flag = Arc::new(AtomicBool::new(false));
    let task_stop_flag = Arc::new(AtomicBool::new(false));
    let active_task = Arc::new(AtomicBool::new(false));
    let escape_stop_slot: EscapeStopSlot = Arc::new(Mutex::new(None));
    let mic_on = Arc::new(AtomicBool::new(false));
    let shared_mic = super::state::SharedMicState::new(super::state::MicState::Off);
    // Bumped on every dispatch so a retired voice runner cannot change the indicator.
    let mic_generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
    // Per run of the app. Persisting consent is Phase 7 item 4.
    let voice_consent = Arc::new(AtomicBool::new(false));
    tlog("starting physical input hooks");
    #[cfg(windows)]
    let hooks_live = start_physical_input_hooks(
        stop_flag.clone(),
        active_task.clone(),
        escape_stop_slot.clone(),
    );
    #[cfg(not(windows))]
    let hooks_live = false;
    tlog(&format!("hooks_live={hooks_live}"));

    let toml_text = load_models_toml();
    let (init_provider_opt, init_model_opt) = {
        let p = prefs.lock().unwrap();
        p.active_selection()
            .map(|(pid, mid)| (Some(pid.to_string()), Some(mid.to_string())))
            .unwrap_or((None, None))
    };
    let model_mic_router = Arc::new(Mutex::new(ModelMicRouter::new(
        init_provider_opt.clone(),
        init_model_opt.clone(),
    )));
    let codex_status_cache = Arc::new(Mutex::new((false, String::new())));
    let siwc_models_cache = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let reply_clear_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let streamed_reply = Arc::new(Mutex::new(StreamedReplyAccumulator::default()));
    let initial_provider_id = init_provider_opt.clone().unwrap_or_default();
    let active_provider_id = Arc::new(Mutex::new(initial_provider_id.clone()));
    let siwc_auth = Arc::new(crate::models::siwc_auth::SiwcAuthManager::production());
    let (init_pid_disp, init_pname, init_pmodel, init_plocal) =
        crate::ui::main_vm::format_selected_provider_display(
            &toml_text,
            init_provider_opt.as_deref(),
            init_model_opt.as_deref(),
        );
    let current_route_label = Arc::new(Mutex::new(
        (!init_pname.is_empty()).then(|| init_pname.clone()),
    ));
    let providers = build_provider_rows_unified(
        &toml_text,
        init_provider_opt.as_deref(),
        init_model_opt.as_deref(),
        false,
        "",
        &[],
    );
    let has_provider_ready = Arc::new(AtomicBool::new(
        providers.iter().any(|p| p.key_configured || p.is_local),
    ));
    tlog(&format!(
        "providers loaded: {} active={}",
        providers.len(),
        if init_pid_disp.is_empty() {
            "none"
        } else {
            &init_pid_disp
        }
    ));

    let (raw_activity, skipped) = find_latest_telemetry_action_log(&data_dir)
        .map(|p| load_action_log_file(&p, 200))
        .unwrap_or_default();
    let all_activity = Arc::new(Mutex::new(raw_activity.clone()));
    let current_activity_filter = Arc::new(Mutex::new("All".to_string()));

    let memory_path = MemoryViewModel::default_store_path();
    let mut mem_loaded = MemoryViewModel::load_from_file(&memory_path);
    mem_loaded.load_markdown_notes(&data_dir.join("memory"));
    let memory_vm = Rc::new(RefCell::new(mem_loaded));
    let session_journal = Arc::new(std::sync::Mutex::new(crate::memory::SessionJournal::new()));
    let schedule_path = crate::ui::schedule::LocalScheduler::default_path();
    let scheduler = Rc::new(RefCell::new(
        crate::ui::schedule::LocalScheduler::load_from(&schedule_path),
    ));
    let sessions_path = SessionStore::default_path(&data_dir);
    let session_store = Arc::new(Mutex::new(SessionStore::load_or_default(&sessions_path)));

    let hotkey_label = {
        let saved = prefs.lock().unwrap().command_bar_hotkey.clone();
        match saved.as_deref() {
            Some("Ctrl+Alt+Space") | Some("") | None => DEFAULT_COMMAND_BAR_HOTKEY.into(),
            Some(custom) => custom.to_string(),
        }
    };

    tlog("creating MainWindow");
    // Main window
    let ui = MainWindow::new()?;
    tlog("MainWindow created");
    ui.set_dark_mode(initial_dark);
    ui.set_theme_choice(theme_choice_label(prefs.lock().unwrap().dark_mode_override).into());
    ui.set_screenshot_consent_label(
        consent_status_label(prefs.lock().unwrap().hosted_screenshot_consent).into(),
    );
    ui.set_high_contrast(prefs.lock().unwrap().high_contrast);
    ui.set_reduce_motion(prefs.lock().unwrap().reduce_motion);
    ui.set_mouse_pauses(prefs.lock().unwrap().mouse_pauses);
    ui.set_keyboard_pauses(prefs.lock().unwrap().keyboard_pauses);
    ui.set_custom_instructions(prefs.lock().unwrap().custom_instructions.as_str().into());
    let (init_cursor_speed, init_cursor_trails, init_action_timer, init_action_timer_ms) = {
        let p = prefs.lock().unwrap();
        (
            p.cursor_speed,
            p.cursor_motion_trails,
            p.action_timer_enabled,
            p.action_timer_ms,
        )
    };
    crate::overlay::hud_snapshot::set_cursor_glide_ms(init_cursor_speed.glide_ms());
    crate::overlay::hud_snapshot::set_cursor_motion_trails(init_cursor_trails);
    ui.set_cursor_speed_label(init_cursor_speed.label().into());
    ui.set_cursor_motion_trails(init_cursor_trails);
    ui.set_action_timer_enabled(init_action_timer);
    ui.set_full_mode_active(initial_full);
    ui.set_full_switch_allowed(hooks_live);
    ui.set_active_tab(MainTab::Home);
    ui.set_active_provider_id(initial_provider_id.as_str().into());
    ui.set_active_provider(init_pname.as_str().into());
    ui.set_active_model(init_pmodel.as_str().into());
    ui.set_active_is_local(init_plocal);
    ui.set_bar_hotkey(hotkey_label.as_str().into());
    ui.set_stop_hotkey(DEFAULT_STOP_HOTKEY.into());
    ui.set_data_dir(data_dir.display().to_string().into());
    // Initialize Benson Schedule & Preferences live state
    {
        let real_launch = crate::ui::launch_at_login::is_enabled();
        let mut p = prefs.lock().unwrap();
        p.launch_at_login = real_launch;
        ui.set_launch_at_login(real_launch);
        ui.set_updates_automatically(p.updates_automatically.unwrap_or(false));
        ui.set_chimes_enabled(p.chimes_enabled);
        ui.set_stealth_exclude_capture(p.stealth_exclude_capture);
        ui.set_remembers_conversation(p.remembers_conversation);
        ui.set_call_me_name(p.call_me_name.as_str().into());
    }
    let build_schedule_rows = |s: &crate::ui::schedule::LocalScheduler| -> Vec<ScheduleRow> {
        s.items()
            .iter()
            .map(|item| ScheduleRow {
                id: item.id.as_str().into(),
                label: item.label.as_str().into(),
                detail: item.detail().into(),
                paused: item.is_paused,
            })
            .collect()
    };
    ui.set_schedule_rows(ModelRc::new(VecModel::from(build_schedule_rows(
        &scheduler.borrow(),
    ))));
    ui.set_skipped_log_lines(skipped as i32);
    ui.set_needs_setup(!has_provider_ready.load(Ordering::Relaxed));
    ui.set_providers(ModelRc::new(VecModel::from(providers)));
    let raw_activity: Vec<_> = raw_activity;
    ui.set_activity_rows(ModelRc::new(VecModel::from(raw_activity)));
    ui.set_memory_rows(ModelRc::new(VecModel::from(
        memory_vm.borrow().visible_rows(),
    )));
    // Initialize Freefall-inspired main menu settings, Helper/Decision model, STT catalog, and app notes
    let app_notes_path = crate::ui::app_notes::default_app_notes_path();
    let app_notes_store = Rc::new(RefCell::new(crate::ui::app_notes::AppNotesStore::load(
        &app_notes_path,
    )));
    let build_app_note_rows =
        |store: &crate::ui::app_notes::AppNotesStore| -> Vec<crate::ui::AppNoteRow> {
            store
                .apps
                .iter()
                .flat_map(|(app, notes)| {
                    notes.iter().map(move |note| crate::ui::AppNoteRow {
                        app: app.as_str().into(),
                        note: note.as_str().into(),
                    })
                })
                .collect()
        };
    ui.set_app_notes(ModelRc::new(VecModel::from(build_app_note_rows(
        &app_notes_store.borrow(),
    ))));
    let build_stt_rows =
        |active_id: &str, downloading: Option<(&str, u8)>| -> Vec<crate::ui::LocalSttRow> {
            build_local_stt_rows(active_id, downloading)
        };
    {
        let mut p = prefs.lock().unwrap();
        let deciders =
            crate::ui::main_vm::load_decider_providers_from_toml(&toml_text, &p.decider_provider);
        let active_decider_name = deciders
            .iter()
            .find(|d| d.id == p.decider_provider.as_str())
            .map(|d| d.name.to_string())
            .unwrap_or_else(|| "Built-in Local (Offline)".into());
        ui.set_decider_provider_id(p.decider_provider.as_str().into());
        ui.set_decider_provider_name(active_decider_name.into());
        ui.set_decider_model(p.decider_model.as_str().into());
        ui.set_decider_endpoint(p.decider_endpoint.as_str().into());
        ui.set_decider_providers(ModelRc::new(VecModel::from(deciders)));
        ui.set_custom_endpoint(p.custom_endpoint.as_str().into());
        ui.set_custom_model(p.custom_model.as_str().into());
        ui.set_use_chatgpt_plan(p.use_chatgpt_plan);
        ui.set_bar_hotkey(hotkey_label.as_str().into());
        ui.set_mic_hotkey(DEFAULT_MIC_HOTKEY.into());
        ui.set_stop_hotkey(format!("{DEFAULT_STOP_HOTKEY} / Esc").into());
        {
            let ss = session_store.lock().unwrap();
            ui.set_active_session_id(ss.active_id().into());
            ui.set_active_session_title(ss.active_title().into());
            ui.set_session_rows(ModelRc::new(VecModel::from(session_rows_from_store(&ss))));
        }
        let init_style = if initial_full {
            match p.execution_style.as_str() {
                "guide" => "guide",
                "background" => "background",
                _ => "drive",
            }
        } else {
            match p.execution_style.as_str() {
                "guide" => "guide",
                _ => "background",
            }
        };
        if p.execution_style != init_style {
            p.execution_style = init_style.to_string();
            let _ = p.save_to(&prefs_path);
        }
        ui.set_execution_style(init_style.into());
        ui.set_background_mode(p.background_mode || init_style == "background");
        ui.set_speed_mode(p.speed_mode.as_str().into());
        ui.set_show_buddy(p.show_buddy);
        ui.set_follow_cursor(p.follow_cursor);
        ui.set_drawing_on(p.drawing_on);
        ui.set_drawings_visible(p.drawings_visible);
        ui.set_confirm_risky(p.confirm_risky);
        ui.set_confirm_countdown_secs(p.confirm_countdown_secs.clamp(1, 10) as i32);
        ui.set_pointer_tolerance(p.pointer_tolerance.as_str().into());
        ui.set_capture_mode(p.capture_mode.as_str().into());
        ui.set_private_app(p.private_app.as_str().into());
        ui.set_hide_password_managers(p.hide_password_managers);
        ui.set_voice_stays_local(p.voice_stays_local);
        ui.set_silence_duration_ms(p.silence_duration_ms.clamp(200, 2000) as i32);
        ui.set_keep_listening_secs(p.keep_listening_secs.clamp(5, 120) as i32);
        ui.set_voice_language(if p.voice_language.is_empty() {
            "Auto".into()
        } else {
            p.voice_language.as_str().into()
        });
        ui.set_microphone_name(if p.microphone_name.is_empty() {
            "System default".into()
        } else {
            p.microphone_name.as_str().into()
        });
        ui.set_speak_replies(p.speak_replies);
        ui.set_tts_engine(p.tts_engine.as_str().into());
        ui.set_tts_rate_pct(p.tts_rate_pct as i32);
        ui.set_stop_extra_hotkey(p.stop_extra_hotkey.as_str().into());
        ui.set_app_version(env!("CARGO_PKG_VERSION").into());
        let active_stt_disp = if p.voice_stays_local {
            p.local_stt_model.as_str()
        } else {
            ""
        };
        ui.set_local_stt_models(ModelRc::new(VecModel::from(build_stt_rows(
            active_stt_disp,
            None,
        ))));
    }
    // Check SIWC status & local STT runtime off the UI thread (zero startup freeze!)
    {
        let ui_w = ui.as_weak();
        thread::spawn(move || {
            let summary = crate::models::siwc_auth::SiwcAuthManager::production().account_summary();
            let (_ok, stt_msg) = (
                true,
                "In-process sherpa-onnx STT ready (Parakeet v2 default; no external server required)."
                    .to_string(),
            );
            let txt = if summary.connected {
                "Signed in with ChatGPT Plus/Pro (SIWC)."
            } else {
                "Not signed in. Paid ChatGPT Plus/Pro plan required."
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(u) = ui_w.upgrade() {
                    u.set_codex_usable(summary.connected);
                    u.set_codex_can_sign_in(!summary.connected);
                    u.set_codex_status_text(txt.into());
                    u.set_stt_runtime_status(stt_msg.into());
                }
            });
        });
    }
    if !hooks_live {
        ui.set_key_feedback(
            "Physical-input verification hook is unavailable; Enable Full is disabled.".into(),
        );
    }
    if let Some(notice) = startup_voice_notice {
        ui.set_stt_feedback(notice.clone().into());
        ui.set_mic_error_message(notice.into());
    }

    // Closing MainWindow hides to tray so Orb/Pill/Panel, hotkeys, and Quit stay alive.
    let ui_hide = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(w) = ui_hide.upgrade() {
            let _ = w.hide();
        }
        slint::CloseRequestResponse::KeepWindowShown
    });

    tlog("creating ConfirmPromptWindow");
    let heartbeat_path = data_dir.join("telemetry").join("ui_heartbeat.log");
    let ui_heartbeat = std::sync::Arc::new(crate::ui::heartbeat::UiHeartbeat::start(
        Duration::from_secs(2),
        heartbeat_path,
    ));
    ui_heartbeat.beat("startup_confirm_window");
    let heartbeat_timer = slint::Timer::default();
    {
        let hb = std::sync::Arc::clone(&ui_heartbeat);
        heartbeat_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(500),
            move || {
                hb.beat("event_loop_tick");
            },
        );
    }
    // Confirmation prompt (Ask mode)
    let confirm = ConfirmPromptWindow::new()?;
    confirm.set_action_timer_enabled(init_action_timer);
    confirm.set_action_timer_ms(init_action_timer_ms.clamp(500, 10_000) as i32);
    confirm.set_dark_mode(initial_dark);
    tlog("ConfirmPromptWindow created");
    type McpReplySlot = (
        u64,
        u64,
        Arc<
            Mutex<
                Option<
                    tokio::sync::oneshot::Sender<crate::overlay::confirm_pipe::ConfirmPipeReply>,
                >,
            >,
        >,
    );
    struct PendingAction {
        ticket: Arc<()>,
        rendered: bool,
        command_text: String,
        target_hwnd: Option<isize>,
        target_title: String,
        controller: ConfirmationController,
        ask_action: crate::control::AskAction,
        overlay_review: Option<(u64, u64)>,
        confirm_token: Option<crate::host::PhysicalConfirmToken>,
        mcp_reply: Option<McpReplySlot>,
        timer_attested: bool,
    }
    impl PendingAction {
        fn admit(slot: &Mutex<Option<Self>>, pending: Self) -> Result<Arc<()>, Box<Self>> {
            let mut slot = slot.lock().unwrap();
            if slot.is_some() {
                return Err(Box::new(pending));
            }
            let ticket = Arc::clone(&pending.ticket);
            *slot = Some(pending);
            Ok(ticket)
        }

        // Hold the slot while updating the surface so a different request cannot
        // be admitted between the identity check and the update.
        fn render(slot: &Mutex<Option<Self>>, ticket: &Arc<()>, draw: impl FnOnce() -> bool) {
            let mut slot = slot.lock().unwrap();
            if let Some(pending) = slot.as_mut()
                && Arc::ptr_eq(&pending.ticket, ticket)
            {
                pending.rendered = draw();
            }
        }

        fn if_idle(slot: &Mutex<Option<Self>>, update: impl FnOnce()) {
            let slot = slot.lock().unwrap();
            if slot.is_none() {
                update();
            }
        }

        fn reject(self, cancel: impl FnOnce(u64)) {
            if let Some((rid, pid, tx)) = self.mcp_reply
                && let Some(tx) = tx.lock().unwrap().take()
            {
                let _ = tx.send(crate::overlay::confirm_pipe::ConfirmPipeReply::deny(
                    rid,
                    pid,
                    "Confirmation unavailable",
                ));
            }
            if let Some((rid, _)) = self.overlay_review {
                cancel(rid);
            }
        }
    }
    let active_confirm: Arc<Mutex<Option<PendingAction>>> = Arc::new(Mutex::new(None));
    #[cfg(windows)]
    let surface_slot: Arc<Mutex<Option<SurfaceHandle>>> = Arc::new(Mutex::new(None));
    let confirm_weak = confirm.as_weak();

    // Listen for risky Ask-mode confirmations from standalone `aries mcp`
    // and display them in the frameless card beneath the Orb/Pill (never focus-stealing).
    #[cfg(windows)]
    {
        let ac_mcp = active_confirm.clone();
        let ss_mcp = surface_slot.clone();
        crate::overlay::confirm_pipe::spawn_confirm_pipe_server(
            crate::overlay::confirm_pipe::confirm_pipe_endpoint(),
            move |req, tx| {
                let target = TargetFingerprint {
                    app: req.target_app.clone(),
                    window_title: req.target_window.clone(),
                    window_id: 0,
                    process_id: None,
                    element_id: None,
                    payload_hash: Some(crate::ui::confirm::hash_payload(&req.action_summary)),
                };
                let ctrl = ConfirmationController::new(
                    req.action_summary.clone(),
                    target,
                    req.ask_action
                        .risk_category()
                        .unwrap_or(crate::control::RiskCategory::UnclassifiedAction),
                    ActionSource::Mcp,
                    req.sensitive,
                    false,
                );
                let ask_action = req.ask_action;
                let tx_slot = Arc::new(Mutex::new(Some(tx)));
                let pending = PendingAction {
                    ticket: Arc::new(()),
                    rendered: false,
                    command_text: String::new(),
                    target_hwnd: None,
                    target_title: req.target_window.clone(),
                    controller: ctrl.clone(),
                    ask_action,
                    overlay_review: None,
                    confirm_token: None,
                    mcp_reply: Some((req.review_id, req.presentation_id, tx_slot)),
                    timer_attested: false,
                };
                let ticket = match PendingAction::admit(&ac_mcp, pending) {
                    Ok(ticket) => ticket,
                    Err(pending) => {
                        pending.reject(|_| {});
                        return;
                    }
                };
                let (title, reason) = format_confirm_card(
                    &ctrl.action_summary,
                    ctrl.category.label(),
                    ctrl.password_refused,
                );
                let rem = ctrl.remaining_seconds;
                let pw_refused = ctrl.password_refused;
                let ss_c = ss_mcp.clone();
                let conf_c = confirm_weak.clone();
                let ac_c = ac_mcp.clone();
                let timer_enabled =
                    matches!(ask_action, crate::control::AskAction::WaitTwoSeconds(_));
                let _ = slint::invoke_from_event_loop(move || {
                    PendingAction::render(&ac_c, &ticket, || {
                        if let Some(c) = conf_c.upgrade() {
                            c.set_action_timer_enabled(timer_enabled);
                            if timer_enabled {
                                c.set_action_timer_ms(2_000);
                            }
                        }
                        if let Some(s) = ss_c.lock().unwrap().as_ref() {
                            s.set_confirm(Some(SurfaceConfirm {
                                title,
                                reason,
                                password_refused: pw_refused,
                                remaining_seconds: rem,
                            }));
                            s.set_status(SurfaceState::WaitingConfirmation, "Ask", "");
                            true
                        } else {
                            false
                        }
                    });
                });
            },
        );
    }

    tlog("creating single system tray");
    // Real Win32 system tray (single instance shared across surface & main callbacks).
    let tray = platform_tray();
    {
        let ss = session_store.lock().unwrap();
        let route_now = current_route_label.lock().unwrap().clone();
        let _ = tray.update(build_quick_panel(route_now, None, &ss));
    }
    tlog("tray created; spawning frameless surface");

    // Real frameless, transparent, always-on-top Orb/Pill/Panel window.
    #[cfg(windows)]
    let (surf_ev_tx, surf_ev_rx) = mpsc::channel::<SurfaceEvent>();
    #[cfg(windows)]
    let (init_orb_x, init_orb_y) = {
        let p = prefs.lock().unwrap();
        (p.orb_x, p.orb_y)
    };
    let init_session_label = session_store.lock().unwrap().active_title().to_string();
    let manual_paused = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let surface = spawn_surface(
        SurfaceInit {
            dark: initial_dark,
            full_mode: initial_full,
            model_label: init_pmodel.clone(),
            model_is_local: init_plocal,
            session_label: init_session_label,
            orb_x: init_orb_x,
            orb_y: init_orb_y,
            recents: load_recent_surface_items(&data_dir),
        },
        surf_ev_tx,
    );
    #[cfg(windows)]
    if let Some(ref s) = surface {
        if let Some(meter) = host.audio_meter() {
            s.attach_audio_meter(meter);
        }
        *surface_slot.lock().unwrap() = Some(s.clone());
    }
    #[cfg(windows)]
    tlog(&format!(
        "spawn_surface returned some={}",
        surface.is_some()
    ));
    #[cfg(windows)]
    if surface.is_none() {
        ui.set_key_feedback(
            "Could not start the floating Orb/Pill window. Check ARIES_UI_TRACE=1 for details."
                .into(),
        );
    }

    #[cfg(windows)]
    if let Some(ref s) = surface {
        let surf_wait = s.clone();
        let mp_wait = manual_paused.clone();
        crate::control::physical_gate::set_waiting_notifier(Some(Arc::new(move |waiting| {
            if mp_wait.load(Ordering::Acquire) {
                return;
            }
            if waiting {
                surf_wait.set_status(
                    SurfaceState::WaitingForUser,
                    "Waiting for you",
                    "Will continue automatically when safe.",
                );
            } else {
                surf_wait.set_status(SurfaceState::Acting, "Working…", "Continuing…");
            }
        })));
    }

    // Helper closure to refresh Activity & Panel recents from telemetry/
    let refresh_activity = {
        let ui_w = ui.as_weak();
        let dd = data_dir.clone();
        let aa = all_activity.clone();
        let af = current_activity_filter.clone();
        #[cfg(windows)]
        let surf_h = surface.clone();
        move || {
            // Also keep Home Recent activity showing the latest 5 rows cleanly; Activity tab shows all 200.
            let (rows, skipped) = find_latest_telemetry_action_log(&dd)
                .map(|p| load_action_log_file(&p, 200))
                .unwrap_or_default();
            let filtered = {
                let mut all = aa.lock().unwrap();
                *all = rows;
                let flt = af.lock().unwrap().clone();
                filter_activity_rows(&all, &flt)
            };
            if let Some(ui) = ui_w.upgrade() {
                ui.set_activity_rows(ModelRc::new(VecModel::from(filtered)));
                ui.set_skipped_log_lines(skipped as i32);
            }
            #[cfg(windows)]
            if let Some(ref s) = surf_h {
                s.set_recents(load_recent_surface_items(&dd));
            }
        }
    };

    // Subscribe to in-process UiOverlayEvent stream from Owner for confirmations,
    // status transitions, waiting-for-user cues, cursor overlay updates, and replies.
    if let Some(mut ui_rx) = overlay_bridge.take_receiver() {
        let ac_ov = active_confirm.clone();
        let cancel_ov = overlay_bridge.clone();
        let ui_ov = ui.as_weak();
        let mp_ov = manual_paused.clone();
        let at_ov = active_task.clone();
        let mic_ov = mic_on.clone();
        let sm_ov = shared_mic.clone();
        let router_ov = model_mic_router.clone();
        let reply_gen_ov = reply_clear_gen.clone();
        let sr_ov = streamed_reply.clone();
        let pr_ov = prefs.clone();
        let conf_ov = confirm.as_weak();
        let ss_ov = session_store.clone();
        let sp_ov = sessions_path.clone();
        let refresh_ov = refresh_activity.clone();
        #[cfg(windows)]
        let surf_ov = surface.clone();
        runtime_handle.spawn(async move {
            use crate::host::UiOverlayEvent;
            while let Some(ev) = ui_rx.recv().await {
                match ev {
                    UiOverlayEvent::ConfirmRequest {
                        review_id,
                        presentation_id,
                        action_summary,
                        target_app,
                        target_window,
                        sensitive,
                        ask_action,
                    } => {
                        let target = TargetFingerprint {
                            app: target_app,
                            window_title: target_window.clone(),
                            window_id: 0,
                            process_id: None,
                            element_id: None,
                            payload_hash: Some(crate::ui::confirm::hash_payload(&action_summary)),
                        };
                        let ctrl = ConfirmationController::new(
                            action_summary,
                            target,
                            ask_action
                                .risk_category()
                                .unwrap_or(crate::control::RiskCategory::UnclassifiedAction),
                            ActionSource::Model,
                            sensitive,
                            false,
                        );
                        let (title, reason) = format_confirm_card(
                            &ctrl.action_summary,
                            ctrl.category.label(),
                            ctrl.password_refused,
                        );
                        let rem = ctrl.remaining_seconds;
                        let pw_refused = ctrl.password_refused;
                        let timer_enabled =
                            matches!(ask_action, crate::control::AskAction::WaitTwoSeconds(_));
                        let pending = PendingAction {
                            ticket: Arc::new(()),
                            rendered: false,
                            command_text: String::new(),
                            target_hwnd: None,
                            target_title: target_window,
                            controller: ctrl,
                            ask_action,
                            overlay_review: Some((review_id, presentation_id)),
                            confirm_token: None,
                            mcp_reply: None,
                            timer_attested: false,
                        };
                        let ticket = match PendingAction::admit(&ac_ov, pending) {
                            Ok(ticket) => ticket,
                            Err(pending) => {
                                pending.reject(|rid| cancel_ov.cancel_review(rid));
                                continue;
                            }
                        };
                        at_ov.store(true, Ordering::Release);
                        #[cfg(windows)]
                        let s_c = surf_ov.clone();
                        let conf_c = conf_ov.clone();
                        let ac_c = ac_ov.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            PendingAction::render(&ac_c, &ticket, || {
                                if let Some(c) = conf_c.upgrade() {
                                    c.set_action_timer_enabled(timer_enabled);
                                    if timer_enabled {
                                        c.set_action_timer_ms(2_000);
                                    }
                                }
                                #[cfg(windows)]
                                if let Some(ref s) = s_c {
                                    s.set_confirm(Some(SurfaceConfirm {
                                        title,
                                        reason,
                                        password_refused: pw_refused,
                                        remaining_seconds: rem,
                                    }));
                                    s.set_status(SurfaceState::WaitingConfirmation, "Ask", "");
                                    return true;
                                }
                                #[cfg(not(windows))]
                                let _ = (title, reason, pw_refused, rem);
                                false
                            });
                        });
                    }
                    UiOverlayEvent::ConfirmClear { presentation_id } => {
                        let mut slot = ac_ov.lock().unwrap();
                        let matches = slot.as_ref().is_some_and(|p| {
                            p.overlay_review
                                .is_some_and(|(_, pid)| pid == presentation_id)
                        });
                        if matches {
                            *slot = None;
                        }
                        drop(slot);
                        if matches {
                            let (timer_enabled, timer_ms) = {
                                let preferences = pr_ov.lock().unwrap();
                                (
                                    preferences.action_timer_enabled,
                                    preferences.action_timer_ms,
                                )
                            };
                            let conf_c = conf_ov.clone();
                            let ac_c = ac_ov.clone();
                            #[cfg(windows)]
                            let s_c = surf_ov.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                PendingAction::if_idle(&ac_c, || {
                                    if let Some(c) = conf_c.upgrade() {
                                        c.set_action_timer_enabled(timer_enabled);
                                        c.set_action_timer_ms(timer_ms.clamp(500, 10_000) as i32);
                                    }
                                    #[cfg(windows)]
                                    if let Some(ref s) = s_c {
                                        s.set_confirm(None);
                                    }
                                });
                            });
                        }
                    }
                    UiOverlayEvent::Status { state, message } => {
                        let is_active = matches!(
                            state.as_str(),
                            "planning"
                                | "acting"
                                | "confirm"
                                | "waiting"
                                | "listening"
                                | "transcribing"
                                | "speaking"
                        );
                        at_ov.store(is_active, Ordering::Release);
                        let is_error = matches!(state.as_str(), "error" | "failed");
                        let ended = matches!(state.as_str(), "stopped" | "muted") || is_error;
                        if mic_ov.load(Ordering::Acquire) || is_error {
                            let mic_st = map_control_status_to_mic_state(&state);
                            if ended {
                                mic_ov.store(false, Ordering::Release);
                                router_ov.lock().unwrap().mark_mic_stopped();
                            }
                            sm_ov.set(mic_st);
                            #[cfg(windows)]
                            if let Some(ref s) = surf_ov {
                                s.set_mic_state(mic_st);
                            }
                            let label = match state.as_str() {
                                "listening" => "Listening",
                                "ready" => "Ready",
                                "transcribing" => "Transcribing…",
                                "speaking" => "Speaking…",
                                "muted" => "Off",
                                "planning" => "Thinking",
                                "acting" => "Acting",
                                "confirm" => "Waiting for your confirmation",
                                "waiting" => "Waiting for you",
                                "paused" => "Paused",
                                "done" => "Done",
                                "error" | "failed" => "Error",
                                _ => "Stopped",
                            };
                            crate::models::speech::log_voice_debug(
                                "status",
                                &format!("state={state} mic_state={label} detail={message}"),
                            );
                            let err_for_ui = is_error.then(|| message.clone());
                            let w = ui_ov.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    if ended {
                                        ui.set_mic_on(false);
                                    }
                                    ui.set_mic_state(label.into());
                                    if let Some(err_msg) = err_for_ui {
                                        ui.set_mic_error_message(err_msg.into());
                                    }
                                }
                            });
                        }
                        let mapped = match state.as_str() {
                            "listening" => (SurfaceState::Idle, "Listening"),
                            "transcribing" => (SurfaceState::Planning, "Transcribing…"),
                            "speaking" => (SurfaceState::Acting, "Speaking…"),
                            "ready" => (SurfaceState::Idle, "Ready"),
                            "muted" => (SurfaceState::Idle, "Mic off"),
                            "planning" => (SurfaceState::Planning, "Planning"),
                            "acting" => (SurfaceState::Acting, "Working…"),
                            "waiting" => (SurfaceState::WaitingForUser, "Waiting for you"),
                            "confirm" => (
                                SurfaceState::WaitingConfirmation,
                                "Waiting for confirmation",
                            ),
                            "paused" => (SurfaceState::Paused, "Paused"),
                            "stopped" => (SurfaceState::Stopped, "Stopped"),
                            "error" | "failed" => (SurfaceState::Failed, "Voice error"),
                            "done" => (SurfaceState::Done, "Done"),
                            _ => (SurfaceState::Acting, "Working…"),
                        };
                        #[cfg(windows)]
                        let s_c = surf_ov.clone();
                        let w = ui_ov.clone();
                        let ref_fn = refresh_ov.clone();
                        let refresh_now = matches!(state.as_str(), "ready" | "done" | "stopped");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w.upgrade() {
                                u.set_status_label(mapped.1.into());
                            }
                            #[cfg(windows)]
                            if let Some(ref s) = s_c {
                                s.set_status(mapped.0, mapped.1, message);
                            }
                            #[cfg(not(windows))]
                            let _ = (mapped, message);
                            if refresh_now {
                                ref_fn();
                            }
                        });
                    }
                    UiOverlayEvent::WaitingForUser(waiting) => {
                        if mp_ov.load(Ordering::Acquire) {
                            continue;
                        }
                        #[cfg(windows)]
                        if let Some(ref s) = surf_ov {
                            if waiting {
                                s.set_status(
                                    SurfaceState::WaitingForUser,
                                    "Waiting for you",
                                    "Will continue automatically when safe.",
                                );
                            } else {
                                s.set_status(SurfaceState::Acting, "Working…", "Continuing…");
                            }
                        }
                        #[cfg(not(windows))]
                        let _ = waiting;
                    }
                    UiOverlayEvent::Cursor {
                        visible,
                        x,
                        y,
                        click,
                    } => {
                        if visible {
                            crate::overlay::hud_snapshot::set_aries_cursor(Some(
                                crate::overlay::hud_snapshot::AriesCursorSnapshot {
                                    x,
                                    y,
                                    clicking: click,
                                    typing: false,
                                    scale_factor: 1.0,
                                },
                            ));
                        } else {
                            crate::overlay::hud_snapshot::set_aries_cursor(None);
                        }
                    }
                    UiOverlayEvent::Reply { text, is_final } => {
                        let trimmed = text.trim().to_string();
                        if trimmed.is_empty() {
                            continue;
                        }
                        sr_ov.lock().unwrap().record_overlay_reply(is_final);
                        if is_final {
                            let mut store = ss_ov.lock().unwrap();
                            let active_id = store.active_id().to_string();
                            store.record_turn_for_session(&active_id, "assistant", &trimmed);
                            if let Err(e) = store.save_to(&sp_ov) {
                                tracing::warn!(
                                    error = %e,
                                    path = %sp_ov.display(),
                                    "failed to save sessions.json"
                                );
                            }
                        }
                        let speak_replies = pr_ov.lock().unwrap().speak_replies;
                        let mic_active = mic_ov.load(Ordering::Acquire);
                        let show_under_pill = !speak_replies || !mic_active;
                        let my_reply_gen = reply_gen_ov.fetch_add(1, Ordering::AcqRel) + 1;
                        let rgen_check = reply_gen_ov.clone();
                        #[cfg(windows)]
                        let s_c = surf_ov.clone();
                        let w = ui_ov.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w.upgrade() {
                                u.set_answer_text(trimmed.as_str().into());
                                u.set_answer_is_error(false);
                            }
                            #[cfg(windows)]
                            if let Some(ref s) = s_c {
                                if mic_active {
                                    if is_final {
                                        s.set_live_caption(&trimmed, "");
                                    } else {
                                        s.set_live_caption("", &trimmed);
                                    }
                                }
                                if show_under_pill {
                                    s.set_reply(Some(trimmed));
                                    if is_final {
                                        let s_clear = s_c.clone();
                                        thread::spawn(move || {
                                            thread::sleep(Duration::from_secs(4));
                                            if rgen_check.load(Ordering::Acquire) != my_reply_gen {
                                                return;
                                            }
                                            let _ = slint::invoke_from_event_loop(move || {
                                                if let Some(ref sc) = s_clear {
                                                    sc.set_reply(None);
                                                }
                                            });
                                        });
                                    }
                                }
                            }
                            #[cfg(not(windows))]
                            let _ = (
                                mic_active,
                                show_under_pill,
                                is_final,
                                rgen_check,
                                my_reply_gen,
                            );
                        });
                    }
                    UiOverlayEvent::Clear => {
                        crate::overlay::hud_snapshot::set_aries_cursor(None);
                        crate::overlay::hud_snapshot::set_action_highlight(None);
                    }
                }
            }
        });
    }

    // Subscribe to control SessionEvent stream so tray state and active_task stay synced with Owner.
    {
        let h_ev = host.clone();
        let tray_ev = tray.clone();
        let route_ev = current_route_label.clone();
        let ss_ev = session_store.clone();
        let at_ev = active_task.clone();
        let mic_ev = mic_on.clone();
        let sm_ev = shared_mic.clone();
        let router_ev = model_mic_router.clone();
        let sr_ev = streamed_reply.clone();
        let pr_ev = prefs.clone();
        let reply_gen_ev = reply_clear_gen.clone();
        #[cfg(windows)]
        let surf_ev = surface.clone();
        let ui_ev = ui.as_weak();
        runtime_handle.spawn(async move {
            let Ok(mut rx) = h_ev.subscribe_events().await else {
                return;
            };
            while let Ok(ev) = rx.recv().await {
                match ev {
                    crate::control::SessionEvent::State(state) => {
                        let running = matches!(
                            state,
                            crate::control::SessionState::Running
                                | crate::control::SessionState::Reviewing
                                | crate::control::SessionState::Listening
                                | crate::control::SessionState::Editing
                        );
                        at_ev.store(running, Ordering::Release);
                        if !running {
                            let finished_streamed = sr_ev.lock().unwrap().finish_turn();
                            if finished_streamed {
                                let speak_replies = pr_ev.lock().unwrap().speak_replies;
                                let mic_active = mic_ev.load(Ordering::Acquire);
                                let show_under_pill = !speak_replies || !mic_active;
                                #[cfg(windows)]
                                if show_under_pill {
                                    let my_gen = reply_gen_ev.load(Ordering::Acquire);
                                    let rgen_check = reply_gen_ev.clone();
                                    let s_clear = surf_ev.clone();
                                    thread::spawn(move || {
                                        thread::sleep(Duration::from_secs(4));
                                        if rgen_check.load(Ordering::Acquire) != my_gen {
                                            return;
                                        }
                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ref sc) = s_clear {
                                                sc.set_reply(None);
                                            }
                                        });
                                    });
                                }
                                #[cfg(not(windows))]
                                let _ = show_under_pill;
                            }
                        }
                        let _ = tray_ev.update(build_quick_panel(
                            route_ev.lock().unwrap().clone(),
                            Some(state),
                            &ss_ev.lock().unwrap(),
                        ));
                    }
                    crate::control::SessionEvent::Text(text) => {
                        let Some(accumulated) = sr_ev.lock().unwrap().push_delta(&text) else {
                            continue;
                        };
                        let speak_replies = pr_ev.lock().unwrap().speak_replies;
                        let mic_active = mic_ev.load(Ordering::Acquire);
                        let show_under_pill = !speak_replies || !mic_active;
                        reply_gen_ev.fetch_add(1, Ordering::AcqRel);
                        #[cfg(windows)]
                        let s_txt = surf_ev.clone();
                        let w = ui_ev.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w.upgrade() {
                                u.set_answer_text(accumulated.as_str().into());
                                u.set_answer_is_error(false);
                            }
                            #[cfg(windows)]
                            if show_under_pill && let Some(ref s) = s_txt {
                                s.set_reply(Some(accumulated));
                            }
                            #[cfg(not(windows))]
                            let _ = show_under_pill;
                        });
                    }
                    crate::control::SessionEvent::Error(err) => {
                        let voice_err = mic_ev.load(Ordering::Acquire) || is_voice_error_text(&err);
                        if voice_err {
                            mic_ev.store(false, Ordering::Release);
                            router_ev.lock().unwrap().mark_mic_stopped();
                            sm_ev.set(super::state::MicState::Error);
                            crate::models::speech::log_voice_debug(
                                "session_error",
                                &format!("err={err}"),
                            );
                        }
                        #[cfg(windows)]
                        let s_err = surf_ev.clone();
                        let w = ui_ev.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            #[cfg(windows)]
                            if voice_err && let Some(ref s) = s_err {
                                s.set_mic_state(super::state::MicState::Error);
                                s.set_status(SurfaceState::Failed, "Voice error", err.as_str());
                            }
                            if let Some(u) = w.upgrade() {
                                u.set_answer_text(err.as_str().into());
                                u.set_answer_is_error(true);
                                if voice_err {
                                    u.set_mic_on(false);
                                    u.set_mic_state("Error".into());
                                    u.set_mic_error_message(err.into());
                                }
                            }
                        });
                    }
                }
            }
        });
    }

    // Real Stop handler (used by Alt+S, single Escape, Stop button, and Tray Stop)
    let trigger_stop = {
        let tsf = task_stop_flag.clone();
        let at = active_task.clone();
        let mp = manual_paused.clone();
        let h_stop = host.clone();
        let rt_stop = runtime_handle.clone();
        let ov_stop = overlay_bridge.clone();
        let ac_stop = active_confirm.clone();
        let conf_stop = confirm.as_weak();
        let dd = data_dir.clone();
        let tray_stop = tray.clone();
        let route_stop = current_route_label.clone();
        #[cfg(windows)]
        let surf_h = surface.clone();
        let ui_w = ui.as_weak();
        let refresh = refresh_activity.clone();
        let mic_stop = mic_on.clone();
        let shared_mic_stop = shared_mic.clone();
        let gen_stop = mic_generation.clone();
        let router_stop = model_mic_router.clone();
        let ss_stop = session_store.clone();
        let sr_stop = streamed_reply.clone();
        Arc::new(move || {
            sr_stop.lock().unwrap().reset();
            let next_gen = router_stop.lock().unwrap().mark_mic_stopped();
            gen_stop.store(next_gen, Ordering::Release);
            mic_stop.store(false, Ordering::Release);
            shared_mic_stop.set(super::state::MicState::Off);
            tsf.store(true, Ordering::Release);
            at.store(false, Ordering::Release);
            mp.store(false, Ordering::Release);
            super::executor::set_manual_paused(false);
            crate::control::physical_gate::clear_physical_key();
            crate::control::physical_gate::set_waiting_for_user(false);
            // Route Stop (including physical Esc) strictly through Host::stop asynchronously
            // so Stop/Esc never stalls the Slint UI thread.
            let h = h_stop.clone();
            rt_stop.spawn(async move {
                let _ = h.stop().await;
                let _ = h.set_muted(true).await;
            });
            let _ = tray_stop.update(build_quick_panel(
                route_stop.lock().unwrap().clone(),
                Some(crate::control::SessionState::Ready),
                &ss_stop.lock().unwrap(),
            ));
            {
                let mut slot = ac_stop.lock().unwrap();
                if let Some(pending) = slot.take() {
                    if let Some((rid, pid, tx_slot)) = pending.mcp_reply
                        && let Some(tx) = tx_slot.lock().unwrap().take()
                    {
                        let _ = tx.send(crate::overlay::confirm_pipe::ConfirmPipeReply::deny(
                            rid,
                            pid,
                            "Stopped by user",
                        ));
                    }
                    if let Some((rid, _pid)) = pending.overlay_review {
                        ov_stop.cancel_review(rid);
                    }
                }
            }
            crate::overlay::hud_snapshot::set_aries_cursor(None);
            crate::overlay::hud_snapshot::set_action_highlight(None);
            let mode = load_authorized_mode();
            log_action(
                &dd,
                ActionSource::Operator,
                mode,
                "stop",
                "Alt+S / Stop",
                None,
                ActionOutcome::Stopped,
                Some("Stopped by user".into()),
            );
            PendingAction::if_idle(&ac_stop, || {
                #[cfg(windows)]
                if let Some(ref s) = surf_h {
                    s.set_confirm(None);
                    s.set_reply(None);
                    s.set_status(
                        SurfaceState::Stopped,
                        "Stopped",
                        "Cancelled immediately. Held keys released.",
                    );
                }
            });
            let w = ui_w.clone();
            let cw = conf_stop.clone();
            let ac_close = ac_stop.clone();
            let ref_fn = refresh.clone();
            let _ = slint::invoke_from_event_loop(move || {
                PendingAction::if_idle(&ac_close, || {
                    if let Some(c) = cw.upgrade() {
                        let _ = c.hide();
                    }
                });
                if let Some(ui) = w.upgrade() {
                    ui.set_status_label("Stopped".into());
                    ui.set_mic_on(false);
                    ui.set_mic_state("Off".into());
                }
                ref_fn();
            });
            #[cfg(windows)]
            if let Some(ref s) = surf_h {
                s.set_mic_state(super::state::MicState::Off);
            }
        })
    };
    *escape_stop_slot.lock().unwrap() = Some(trigger_stop.clone());

    // Real manual Pause & Resume handlers shared by Pill Resume button and Tray Pause/Resume.
    let trigger_pause = {
        let at = active_task.clone();
        let mp = manual_paused.clone();
        let h_p = host.clone();
        let rt_p = runtime_handle.clone();
        let tray_p = tray.clone();
        let route_p = current_route_label.clone();
        let ss_p = session_store.clone();
        #[cfg(windows)]
        let surf_p = surface.clone();
        Arc::new(move || {
            if !at.load(Ordering::Acquire) {
                return;
            }
            mp.store(true, Ordering::Release);
            super::executor::set_manual_paused(true);
            let h = h_p.clone();
            rt_p.spawn(async move {
                let _ = h.pause().await;
            });
            let _ = tray_p.update(build_quick_panel(
                route_p.lock().unwrap().clone(),
                Some(crate::control::SessionState::Paused),
                &ss_p.lock().unwrap(),
            ));
            #[cfg(windows)]
            if let Some(ref s) = surf_p {
                s.set_status(
                    SurfaceState::Paused,
                    "Paused",
                    "Click Resume to continue or Stop to end.",
                );
            }
        })
    };

    let trigger_resume = {
        let at = active_task.clone();
        let mp = manual_paused.clone();
        let h_r = host.clone();
        let rt_r = runtime_handle.clone();
        let tray_r = tray.clone();
        let route_r = current_route_label.clone();
        let ss_r = session_store.clone();
        #[cfg(windows)]
        let surf_r = surface.clone();
        Arc::new(move || {
            let h = h_r.clone();
            rt_r.spawn(async move {
                let _ = h.resume().await;
            });
            mp.store(false, Ordering::Release);
            super::executor::set_manual_paused(false);
            let running = at.load(Ordering::Acquire);
            let _ = tray_r.update(build_quick_panel(
                route_r.lock().unwrap().clone(),
                Some(if running {
                    crate::control::SessionState::Running
                } else {
                    crate::control::SessionState::Ready
                }),
                &ss_r.lock().unwrap(),
            ));
            #[cfg(windows)]
            if let Some(ref s) = surf_r {
                if running {
                    s.set_status(SurfaceState::Acting, "Working…", "Continuing task…");
                } else {
                    s.set_status(SurfaceState::Idle, "Ready", "");
                }
            }
        })
    };

    // Helper: create/switch/clear isolated session and reset the control session so zero context leaks.
    let apply_session_change = {
        let ss = session_store.clone();
        let sp = sessions_path.clone();
        let h_s = host.clone();
        let rt_s = runtime_handle.clone();
        let ov_s = overlay_bridge.clone();
        let at = active_task.clone();
        let tsf = task_stop_flag.clone();
        let mp = manual_paused.clone();
        let mic_s = mic_on.clone();
        let shared_mic_s = shared_mic.clone();
        let gen_s = mic_generation.clone();
        let router_s = model_mic_router.clone();
        let ac_s = active_confirm.clone();
        let tray_s = tray.clone();
        let route_s = current_route_label.clone();
        let sr_s = streamed_reply.clone();
        let ui_s = ui.as_weak();
        #[cfg(windows)]
        let surf_s = surface.clone();
        Arc::new(move |action: Option<&str>| {
            // action = None -> new session; Some(id) -> switch to existing session id.
            let (active_id, title, rows, last_reply) = {
                let mut store = ss.lock().unwrap();
                match action {
                    None => {
                        let _ = store.new_session(None);
                    }
                    Some(id) => {
                        if !store.switch_to(id) {
                            return;
                        }
                    }
                }
                if let Err(e) = store.save_to(&sp) {
                    tracing::warn!(error = %e, path = %sp.display(), "failed to save sessions.json");
                }
                (
                    store.active_id().to_string(),
                    store.active_title().to_string(),
                    session_rows_from_store(&store),
                    store.last_assistant_reply().unwrap_or("").to_string(),
                )
            };
            // Reset control session and mic/pause state so old context NEVER bleeds over.
            sr_s.lock().unwrap().reset();
            let next_gen = router_s.lock().unwrap().mark_mic_stopped();
            gen_s.store(next_gen, Ordering::Release);
            mic_s.store(false, Ordering::Release);
            shared_mic_s.set(super::state::MicState::Off);
            mp.store(false, Ordering::Release);
            super::executor::set_manual_paused(false);
            tsf.store(true, Ordering::Release);
            at.store(false, Ordering::Release);
            let pending = ac_s.lock().unwrap().take();
            if let Some(pending) = pending {
                pending.reject(|rid| ov_s.cancel_review(rid));
            }
            let h = h_s.clone();
            rt_s.spawn(async move {
                let _ = h.reset_session().await;
            });
            let _ = tray_s.update(build_quick_panel(
                route_s.lock().unwrap().clone(),
                Some(crate::control::SessionState::Ready),
                &ss.lock().unwrap(),
            ));
            PendingAction::if_idle(&ac_s, || {
                #[cfg(windows)]
                if let Some(ref s) = surf_s {
                    s.set_confirm(None);
                    s.set_reply(None);
                    s.set_mic_state(super::state::MicState::Off);
                    s.set_session_label(title.clone());
                    s.set_status(SurfaceState::Idle, "Ready", "");
                }
            });
            let w = ui_s.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(u) = w.upgrade() {
                    u.set_active_session_id(active_id.into());
                    u.set_active_session_title(title.into());
                    u.set_session_rows(ModelRc::new(VecModel::from(rows)));
                    u.set_answer_text(last_reply.into());
                    u.set_answer_is_error(false);
                    u.set_status_label("Ready".into());
                    u.set_mic_on(false);
                    u.set_mic_state("Off".into());
                }
            });
        })
    };

    // Real 1-second countdown timer driving the frameless confirmation card beneath Orb/Pill.
    let _confirm_timer = slint::Timer::default();
    #[cfg(windows)]
    {
        let ac_t = active_confirm.clone();
        let ov_t = overlay_bridge.clone();
        let surf_t = surface.clone();
        _confirm_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(1),
            move || {
                let update = {
                    let mut slot = ac_t.lock().unwrap();
                    let Some(pending) = slot.as_mut() else {
                        return;
                    };
                    let outcome = pending.controller.tick_second();
                    if outcome == crate::ui::confirm::ConfirmationOutcome::TimedOut {
                        let taken = slot.take().unwrap();
                        Err(taken)
                    } else {
                        let cat = format!("{:?}", pending.controller.category);
                        let (title, reason) = format_confirm_card(
                            &pending.controller.action_summary,
                            &cat,
                            pending.controller.password_refused,
                        );
                        Ok((
                            Arc::clone(&pending.ticket),
                            pending.rendered,
                            SurfaceConfirm {
                                title,
                                reason,
                                password_refused: pending.controller.password_refused,
                                remaining_seconds: pending.controller.remaining_seconds,
                            },
                        ))
                    }
                };
                match update {
                    Ok((ticket, true, card)) => {
                        PendingAction::render(&ac_t, &ticket, || {
                            if let Some(ref s) = surf_t {
                                s.set_confirm(Some(card));
                                true
                            } else {
                                false
                            }
                        });
                    }
                    Ok((_, false, _)) => {}
                    Err(expired) => {
                        if let Some((rid, pid, tx_slot)) = expired.mcp_reply
                            && let Some(tx) = tx_slot.lock().unwrap().take()
                        {
                            let _ = tx.send(crate::overlay::confirm_pipe::ConfirmPipeReply::deny(
                                rid,
                                pid,
                                "Confirmation timed out",
                            ));
                        }
                        if let Some((rid, _pid)) = expired.overlay_review {
                            ov_t.cancel_review(rid);
                        }
                        PendingAction::if_idle(&ac_t, || {
                            if let Some(ref s) = surf_t {
                                s.set_confirm(None);
                                s.set_status(
                                    SurfaceState::Stopped,
                                    "Denied",
                                    "Confirmation timed out.",
                                );
                            }
                        });
                    }
                }
            },
        );
    }

    // Real command dispatch worker routing all Pill/Panel/MainWindow commands
    // through the single in-process Host control plane (zero child process spawn).
    #[cfg(windows)]
    let dispatch_cmd = {
        let surf_h = surface.clone();
        let conf_w = confirm.as_weak();
        let ac = active_confirm.clone();
        let dd = data_dir.clone();
        let hk = hotkey_label.clone();
        let tsf = task_stop_flag.clone();
        let at = active_task.clone();
        let h_d = host.clone();
        let rt_d = runtime_handle.clone();
        let hpr = has_provider_ready.clone();
        let pr_d = prefs.clone();
        let ss_d = session_store.clone();
        let sp_d = sessions_path.clone();
        let refresh = refresh_activity.clone();
        let ui_d = ui.as_weak();
        let gen_d = mic_generation.clone();
        let router_d = model_mic_router.clone();
        let sr_d = streamed_reply.clone();
        move |text: String,
              target_hwnd: Option<isize>,
              target_title: String,
              approved_once: bool,
              voice: bool| {
            if voice {
                if let Some(ui) = ui_d.upgrade() {
                    ui.invoke_toggle_mic();
                }
                return;
            }
            if ac.lock().unwrap().is_some() {
                return;
            }
            let req_meta = router_d.lock().unwrap().begin_request();
            let req_gen = req_meta.as_ref().map(|(g, _, _)| *g);
            let my_generation = gen_d.fetch_add(1, Ordering::AcqRel) + 1;
            let s_bg = surf_h.clone();
            let c_bg = conf_w.clone();
            let ac_bg = ac.clone();
            let dd_bg = dd.clone();
            let hk_bg = hk.clone();
            let tsf_bg = tsf.clone();
            let at_bg = at.clone();
            let h_bg = h_d.clone();
            let rt_bg = rt_d.clone();
            let gen_bg = gen_d.clone();
            let router_bg = router_d.clone();
            let ui_bg = ui_d.clone();
            let ready = hpr.load(Ordering::Relaxed);
            let pr_bg = pr_d.clone();
            let ss_bg = ss_d.clone();
            let sp_bg = sp_d.clone();
            let ref_bg = refresh.clone();
            PendingAction::if_idle(&ac, || {
                if let Some(ref s) = surf_h {
                    s.set_confirm(None);
                    s.set_reply(None);
                }
            });
            sr_d.lock().unwrap().reset();
            tsf.store(false, Ordering::Release);
            at.store(true, Ordering::Release);
            if let Some(ref s) = surf_h {
                s.set_status(SurfaceState::Acting, "Working…", text.as_str());
            }
            thread::spawn(move || {
                if gen_bg.load(Ordering::Acquire) != my_generation {
                    if let Some(rg) = req_gen {
                        router_bg.lock().unwrap().finish_request(rg);
                    }
                    at_bg.store(false, Ordering::Release);
                    return;
                }
                let exec_style = pr_bg.lock().unwrap().execution_style.clone();
                if !text.trim().is_empty() {
                    let mut store = ss_bg.lock().unwrap();
                    store.record_turn("user", &text);
                    let _ = store.save_to(&sp_bg);
                }
                // All parsing (`instant::parse_aries`), model routing, permission gating,
                // preflight, verification, focus handling, and logging run inside control.
                let outcome = execute_surface_command_with_style(
                    h_bg.as_ref(),
                    &rt_bg,
                    &text,
                    target_hwnd,
                    &target_title,
                    &hk_bg,
                    DEFAULT_STOP_HOTKEY,
                    &dd_bg,
                    &tsf_bg,
                    approved_once,
                    ready,
                    &exec_style,
                );
                let delegated = matches!(outcome, CommandOutcome::DelegateModel { .. });
                if !delegated {
                    if let Some(rg) = req_gen {
                        router_bg.lock().unwrap().finish_request(rg);
                    }
                    at_bg.store(false, Ordering::Release);
                }
                crate::overlay::hud_snapshot::set_aries_cursor(None);
                let _ = slint::invoke_from_event_loop(move || {
                    match outcome {
                        CommandOutcome::Done { title, detail, .. } => {
                            if let Some(ref s) = s_bg {
                                s.set_status(SurfaceState::Done, title, detail);
                            }
                        }
                        CommandOutcome::Failed { title, detail } => {
                            if let Some(ref s) = s_bg {
                                s.set_status(SurfaceState::Failed, title, detail);
                            }
                        }
                        CommandOutcome::Stopped { title, detail } => {
                            if let Some(ref s) = s_bg {
                                s.set_status(SurfaceState::Stopped, title, detail);
                            }
                        }
                        CommandOutcome::DelegateModel { prompt } => {
                            let h = h_bg.clone();
                            let at_del = at_bg.clone();
                            let router_del = router_bg.clone();
                            let s_del = s_bg.clone();
                            let ui_del = ui_bg.clone();
                            let ref_del = ref_bg.clone();
                            rt_bg.spawn(async move {
                                let res = h
                                    .command(crate::control::CommandOrigin::LocalText, prompt)
                                    .await;
                                let still_current = req_gen
                                    .map(|rg| router_del.lock().unwrap().finish_request(rg))
                                    .unwrap_or(true);
                                at_del.store(false, Ordering::Release);
                                if !still_current {
                                    return;
                                }
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Err(err) = res {
                                        let msg = if h.is_brain_disabled() {
                                            crate::ui::main_vm::NO_MODEL_SELECTED_MIC_MSG
                                                .replace("before using the mic", "first")
                                        } else {
                                            err.to_string()
                                        };
                                        if let Some(ref s) = s_del {
                                            s.set_status(
                                                SurfaceState::Failed,
                                                "Failed",
                                                msg.as_str(),
                                            );
                                        }
                                        if let Some(u) = ui_del.upgrade() {
                                            u.set_answer_text(msg.into());
                                            u.set_answer_is_error(true);
                                        }
                                    }
                                    ref_del();
                                });
                            });
                        }
                        CommandOutcome::NeedsConfirmation {
                            command_text,
                            action_summary,
                            category,
                            target_app,
                            target_window,
                            target_hwnd,
                        } => {
                            if gen_bg.load(Ordering::Acquire) != my_generation {
                                return;
                            }
                            let target = TargetFingerprint {
                                app: target_app,
                                window_title: target_window.clone(),
                                window_id: target_hwnd.unwrap_or(0) as u64,
                                process_id: None,
                                element_id: None,
                                payload_hash: Some(crate::ui::confirm::hash_payload(&command_text)),
                            };
                            let ctrl = ConfirmationController::new(
                                action_summary,
                                target,
                                category,
                                ActionSource::Operator,
                                false,
                                false,
                            );
                            let cat_str = format!("{:?}", ctrl.category);
                            let (title, reason) = format_confirm_card(
                                &ctrl.action_summary,
                                &cat_str,
                                ctrl.password_refused,
                            );
                            let rem = ctrl.remaining_seconds;
                            let pw_refused = ctrl.password_refused;
                            let pending = PendingAction {
                                ticket: Arc::new(()),
                                rendered: false,
                                command_text,
                                target_hwnd,
                                target_title: target_window,
                                controller: ctrl,
                                ask_action: crate::control::AskAction::Allow,
                                overlay_review: None,
                                confirm_token: None,
                                mcp_reply: None,
                                timer_attested: false,
                            };
                            let Ok(ticket) = PendingAction::admit(&ac_bg, pending) else {
                                return;
                            };
                            let _ = &c_bg;
                            PendingAction::render(&ac_bg, &ticket, || {
                                if let Some(ref s) = s_bg {
                                    s.set_confirm(Some(SurfaceConfirm {
                                        title,
                                        reason,
                                        password_refused: pw_refused,
                                        remaining_seconds: rem,
                                    }));
                                    s.set_status(SurfaceState::WaitingConfirmation, "Ask", "");
                                    true
                                } else {
                                    false
                                }
                            });
                        }
                    }
                    ref_bg();
                });
            });
        }
    };

    // Process events coming back from the native surface thread
    #[cfg(windows)]
    {
        let stop_ev = stop_flag.clone();
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let tstop = trigger_stop.clone();
        let tresume = trigger_resume.clone();
        let tses = apply_session_change.clone();
        let disp = dispatch_cmd.clone();
        let tray_ev = tray.clone();
        let surf_h = surface.clone();
        let h_ev = host.clone();
        let rt_ev = runtime_handle.clone();
        let ss_ev = session_store.clone();
        let route_ev = current_route_label.clone();
        let conf_ev = confirm.as_weak();
        let _ = thread::Builder::new()
            .name("aries-surface-events".into())
            .spawn(move || {
                while !stop_ev.load(Ordering::Relaxed) {
                    let Ok(ev) = surf_ev_rx.recv_timeout(Duration::from_millis(120)) else {
                        continue;
                    };
                    let ui_w = ui_w.clone();
                    let pr = pr.clone();
                    let pp = pp.clone();
                    let tstop = tstop.clone();
                    let tresume = tresume.clone();
                    let tses = tses.clone();
                    let disp = disp.clone();
                    let tray_ev = tray_ev.clone();
                    let surf_h = surf_h.clone();
                    let h_ev = h_ev.clone();
                    let rt_ev = rt_ev.clone();
                    let ss_ev = ss_ev.clone();
                    let route_ev = route_ev.clone();
                    let conf_ev = conf_ev.clone();
                    let _ = slint::invoke_from_event_loop(move || match ev {
                        SurfaceEvent::Submit {
                            text,
                            target_hwnd,
                            target_title,
                        } => disp(text, target_hwnd, target_title, false, false),
                        SurfaceEvent::ToggleMic => {
                            if let Some(ui) = ui_w.upgrade() {
                                ui.invoke_toggle_mic();
                            }
                        }
                        SurfaceEvent::Stop => tstop(),
                        SurfaceEvent::Resume => tresume(),
                        SurfaceEvent::ConfirmAllow => {
                            if let Some(c) = conf_ev.upgrade() {
                                c.invoke_allow_once_clicked();
                            }
                        }
                        SurfaceEvent::ConfirmDeny => {
                            if let Some(c) = conf_ev.upgrade() {
                                c.invoke_deny_clicked();
                            }
                        }
                        SurfaceEvent::NewSession => {
                            tses(None);
                        }
                        SurfaceEvent::DismissReply => {
                            if let Some(ref s) = surf_h {
                                s.set_reply(None);
                            }
                        }
                        SurfaceEvent::SwitchToAsk => {
                            let _ = store_ask_mode();
                            set_full_mode_indicator(false);
                            let next_style = {
                                let mut p = pr.lock().unwrap();
                                if p.execution_style == "drive" {
                                    p.execution_style = "background".into();
                                    let _ = p.save_to(&pp);
                                }
                                p.execution_style.clone()
                            };
                            let mode = execution_mode_for_style(&next_style);
                            let h = h_ev.clone();
                            rt_ev.spawn(async move {
                                let _ = h.set_permission_mode_ask().await;
                                let _ = h.set_execution_mode(mode).await;
                            });
                            let _ = tray_ev.update(build_quick_panel(
                                route_ev.lock().unwrap().clone(),
                                None,
                                &ss_ev.lock().unwrap(),
                            ));
                            if let Some(ui) = ui_w.upgrade() {
                                ui.set_full_mode_active(false);
                                ui.set_execution_style(next_style.into());
                            }
                            if let Some(ref s) = surf_h {
                                s.set_full(false);
                            }
                        }
                        SurfaceEvent::ToggleDark(dark) => {
                            if let Some(ui) = ui_w.upgrade() {
                                ui.set_dark_mode(dark);
                            }
                            let mut p = pr.lock().unwrap();
                            p.dark_mode_override = Some(dark);
                            let _ = p.save_to(&pp);
                        }
                        SurfaceEvent::OrbMoved { x, y } => {
                            let mut p = pr.lock().unwrap();
                            p.orb_x = Some(x);
                            p.orb_y = Some(y);
                            let _ = p.save_to(&pp);
                        }
                    });
                }
            });
    }

    // Starting the "Ask First" countdown ring requires real physical input AT t=0
    // so injected/UIA clicks can never even start the ring.
    {
        let conf_w = confirm.as_weak();
        let ac = active_confirm.clone();
        let ov_t = overlay_bridge.clone();
        let hb_timer = std::sync::Arc::clone(&ui_heartbeat);
        confirm.on_allow_timer_triggered(move || {
            hb_timer.beat("on_allow_timer_triggered");
            let outcome = {
                let mut slot = ac.lock().unwrap();
                if let Some(pending) = slot.as_mut() {
                    if !pending.rendered {
                        return;
                    }
                    let current = pending.controller.target.clone();
                    let mut probe = pending.controller.clone();
                    match probe.try_allow_once_with_physical_gate(&current) {
                        Ok(()) => {
                            if let Some((rid, pid)) = pending.overlay_review {
                                match ov_t.begin_physical_confirm(rid, pid) {
                                    Some(token) => {
                                        pending.confirm_token = Some(token);
                                        pending.timer_attested = true;
                                        Ok(())
                                    }
                                    None => {
                                        pending.confirm_token = None;
                                        pending.timer_attested = false;
                                        Err("Blocked: confirmation requires a real click or keypress on the active prompt.")
                                    }
                                }
                            } else {
                                pending.timer_attested = true;
                                Ok(())
                            }
                        }
                        Err(err) => {
                            pending.confirm_token = None;
                            pending.timer_attested = false;
                            Err(err.plain_message())
                        }
                    }
                } else {
                    return;
                }
            };
            if let Some(c) = conf_w.upgrade() {
                match outcome {
                    Ok(()) => {
                        c.set_decision_notice("".into());
                        c.invoke_begin_allow_timer();
                    }
                    Err(msg) => {
                        c.set_decision_notice(msg.into());
                    }
                }
            }
        });
    }
    {
        let ac = active_confirm.clone();
        confirm.on_allow_timer_cancelled(move || {
            let mut slot = ac.lock().unwrap();
            if let Some(pending) = slot.as_mut() {
                pending.confirm_token = None;
                pending.timer_attested = false;
            }
        });
    }

    // Confirmation Allow once -> strictly verified by physical_gate (or bound t=0 timer attestation),
    // then delivers the approved review activation in-process via UiOverlayBridge.
    let conf_w = confirm.as_weak();
    let ac = active_confirm.clone();
    let ov_allow = overlay_bridge.clone();
    #[cfg(windows)]
    let disp_conf = dispatch_cmd.clone();
    #[cfg(windows)]
    let surf_allow = surface.clone();
    let hb_allow = std::sync::Arc::clone(&ui_heartbeat);
    let pr_allow = prefs.clone();
    confirm.on_allow_once_clicked(move || {
        hb_allow.beat("on_allow_once_clicked");
        enum AllowAction {
            Mcp(u64, u64, Arc<Mutex<Option<tokio::sync::oneshot::Sender<crate::overlay::confirm_pipe::ConfirmPipeReply>>>>),
            Overlay(u64, u64, Option<crate::host::PhysicalConfirmToken>),
            #[cfg(windows)]
            Dispatch(String, Option<isize>, String),
            #[cfg(not(windows))]
            HideOnly,
            Notice(String),
        }
        let (action, ticket) = {
            let mut slot = ac.lock().unwrap();
            let Some(pending) = slot.as_mut() else {
                return;
            };
            if !pending.rendered {
                return;
            }
            let ticket = Arc::clone(&pending.ticket);
            let current = pending.controller.target.clone();
            let attested = pending.timer_attested;
            let token = pending.confirm_token.take();
            pending.timer_attested = false;
            let result = if attested {
                pending
                    .controller
                    .try_allow_once(
                        crate::ui::confirm::ConfirmationInputOrigin::PhysicalMouse,
                        &current,
                    )
            } else {
                pending.controller.try_allow_once_with_physical_gate(&current)
            };
            let action = match result {
                Ok(()) => {
                    if let Some((review_id, presentation_id, tx_slot)) = pending.mcp_reply.clone() {
                        *slot = None;
                        AllowAction::Mcp(review_id, presentation_id, tx_slot)
                    } else if let Some((review_id, presentation_id)) = pending.overlay_review {
                        *slot = None;
                        AllowAction::Overlay(review_id, presentation_id, token)
                    } else {
                        #[cfg(windows)]
                        let act = AllowAction::Dispatch(
                            pending.command_text.clone(),
                            pending.target_hwnd,
                            pending.target_title.clone(),
                        );
                        #[cfg(not(windows))]
                        let act = AllowAction::HideOnly;
                        *slot = None;
                        act
                    }
                }
                Err(err) => AllowAction::Notice(err.plain_message().to_string()),
            };
            (action, ticket)
        };
        if !matches!(&action, AllowAction::Notice(_)) {
            let (timer_enabled, timer_ms) = {
                let preferences = pr_allow.lock().unwrap();
                (preferences.action_timer_enabled, preferences.action_timer_ms)
            };
            if let Some(c) = conf_w.upgrade() {
                c.set_action_timer_enabled(timer_enabled);
                c.set_action_timer_ms(timer_ms.clamp(500, 10_000) as i32);
            }
        }
        match action {
            AllowAction::Mcp(review_id, presentation_id, tx_slot) => {
                if let Some(tx) = tx_slot.lock().unwrap().take() {
                    let _ = tx.send(crate::overlay::confirm_pipe::ConfirmPipeReply {
                        review_id,
                        presentation_id,
                        allow: true,
                        verified_physical: true,
                        reason: "approved".into(),
                    });
                }
                PendingAction::if_idle(&ac, || {
                    #[cfg(windows)]
                    if let Some(ref s) = surf_allow {
                        s.set_confirm(None);
                        s.set_status(SurfaceState::Acting, "Working…", "");
                    }
                    if let Some(c) = conf_w.upgrade() {
                        let _ = c.hide();
                    }
                });
            }
            AllowAction::Overlay(review_id, presentation_id, token) => {
                let confirmed = match token {
                    Some(tok) => ov_allow.confirm_with_token(tok),
                    None => ov_allow.confirm_if_physical(review_id, presentation_id),
                };
                if confirmed {
                    PendingAction::if_idle(&ac, || {
                        #[cfg(windows)]
                        if let Some(ref s) = surf_allow {
                            s.set_confirm(None);
                            s.set_status(SurfaceState::Acting, "Working…", "");
                        }
                        if let Some(c) = conf_w.upgrade() {
                            let _ = c.hide();
                        }
                    });
                } else {
                    let msg = "Try clicking Allow again — physical input check expired or prompt changed.";
                    PendingAction::render(&ac, &ticket, || {
                        #[cfg(windows)]
                        if let Some(ref s) = surf_allow {
                            s.set_confirm(Some(SurfaceConfirm {
                            title: "Try clicking Allow again".into(),
                            reason: msg.into(),
                            password_refused: false,
                            remaining_seconds: 25,
                            }));
                        }
                        if let Some(c) = conf_w.upgrade() {
                            c.set_decision_notice(msg.into());
                        }
                        true
                    });
                }
            }
            #[cfg(windows)]
            AllowAction::Dispatch(cmd, hwnd, title) => {
                PendingAction::if_idle(&ac, || {
                    if let Some(ref s) = surf_allow {
                        s.set_confirm(None);
                    }
                    if let Some(c) = conf_w.upgrade() {
                        let _ = c.hide();
                    }
                });
                disp_conf(cmd, hwnd, title, true, false);
            }
            #[cfg(not(windows))]
            AllowAction::HideOnly => {
                PendingAction::if_idle(&ac, || {
                    if let Some(c) = conf_w.upgrade() {
                        let _ = c.hide();
                    }
                });
            }
            AllowAction::Notice(msg) => {
                PendingAction::render(&ac, &ticket, || {
                #[cfg(windows)]
                if let Some(ref s) = surf_allow {
                    s.set_confirm(Some(SurfaceConfirm {
                        title: "Try clicking Allow again".into(),
                        reason: msg.clone(),
                        password_refused: false,
                        remaining_seconds: 25,
                    }));
                }
                if let Some(c) = conf_w.upgrade() {
                    c.set_decision_notice(msg.into());
                }
                true
                });
            }
        }
    });

    let conf_w = confirm.as_weak();
    let ac = active_confirm.clone();
    let ov_deny = overlay_bridge.clone();
    let pr_deny = prefs.clone();
    #[cfg(windows)]
    let surf_deny = surface.clone();
    confirm.on_deny_clicked(move || {
        let was_review = {
            let mut slot = ac.lock().unwrap();
            if slot.as_ref().is_some_and(|pending| !pending.rendered) {
                return;
            }
            if let Some(pending) = slot.take() {
                let mut ctrl = pending.controller;
                ctrl.deny_via_escape();
                if let Some((review_id, presentation_id, tx_slot)) = pending.mcp_reply {
                    if let Some(tx) = tx_slot.lock().unwrap().take() {
                        let _ = tx.send(crate::overlay::confirm_pipe::ConfirmPipeReply::deny(
                            review_id,
                            presentation_id,
                            "Denied by user",
                        ));
                    }
                    true
                } else if let Some((review_id, _presentation_id)) = pending.overlay_review {
                    ov_deny.cancel_review(review_id);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        PendingAction::if_idle(&ac, || {
            if let Some(c) = conf_w.upgrade() {
                let (timer_enabled, timer_ms) = {
                    let preferences = pr_deny.lock().unwrap();
                    (
                        preferences.action_timer_enabled,
                        preferences.action_timer_ms,
                    )
                };
                c.set_action_timer_enabled(timer_enabled);
                c.set_action_timer_ms(timer_ms.clamp(500, 10_000) as i32);
                let _ = c.hide();
            }
            #[cfg(windows)]
            if let Some(ref s) = surf_deny {
                s.set_confirm(None);
                if !was_review {
                    s.set_status(SurfaceState::Stopped, "Denied", "Action was denied.");
                }
            }
            #[cfg(not(windows))]
            let _ = was_review;
        });
    });

    // Main window button opens the Pill surface with input focused.
    #[cfg(windows)]
    {
        let surf_open = surface.clone();
        ui.on_open_command_bar(move || {
            let (hwnd, title) = capture_external_foreground();
            if let Some(ref s) = surf_open {
                s.open_from_hotkey(hwnd, title);
            }
        });
    }

    // Mic button and Alt+Space. Refuses cleanly if no model is selected;
    // audio leaves the PC only after a physical "Allow" (offline loopback routes stay local).
    #[cfg(windows)]
    {
        let mic = mic_on.clone();
        let gen_mic = mic_generation.clone();
        let router_mic = model_mic_router.clone();
        let tsf_mic = task_stop_flag.clone();
        let shared_mic_cb = shared_mic.clone();
        let surf_mic = surface.clone();
        let h_mic = host.clone();
        let rt_mic = runtime_handle.clone();
        let consent = voice_consent.clone();
        let pr_mic = prefs.clone();
        let dd_mic = data_dir.clone();
        let toml_mic = toml_text.clone();
        let ui_w = ui.as_weak();
        ui.on_toggle_mic(move || {
            let (custom_ep, voice_local, stt_model) = {
                let p = pr_mic.lock().unwrap();
                let ep = p.custom_endpoint.trim().to_string();
                (
                    (!ep.is_empty()).then_some(ep),
                    p.voice_stays_local,
                    p.local_stt_model.clone(),
                )
            };
            let (sel_pid, sel_mid) = router_mic
                .lock()
                .unwrap()
                .active_selection()
                .map(|(p, m)| (Some(p.to_string()), Some(m.to_string())))
                .unwrap_or((None, None));
            let local_route = is_local_voice_route(
                &toml_mic,
                sel_pid.as_deref(),
                custom_ep.as_deref(),
                None,
                voice_local,
            );
            let route_tag = format_voice_route_tag(
                &toml_mic,
                sel_pid.as_deref(),
                sel_mid.as_deref(),
                custom_ep.as_deref(),
                voice_local,
                &stt_model,
            );
            let decision = router_mic
                .lock()
                .unwrap()
                .request_mic_toggle(local_route || consent.load(Ordering::Acquire));
            match decision {
                MicToggleDecision::TurnOff { new_generation } => {
                    gen_mic.store(new_generation, Ordering::Release);
                    tsf_mic.store(false, Ordering::Release);
                    crate::models::speech::log_voice_debug(
                        "mic_off",
                        &format!("route={route_tag}"),
                    );
                    let h = h_mic.clone();
                    rt_mic.spawn(async move {
                        let _ = h.set_muted(true).await;
                    });
                    mic.store(false, Ordering::Release);
                    shared_mic_cb.set(super::state::MicState::Off);
                    if let Some(ref s) = surf_mic {
                        s.set_mic_state(super::state::MicState::Off);
                    }
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_mic_on(false);
                        ui.set_mic_state("Off".into());
                    }
                }
                MicToggleDecision::RefusedNoModel { message } => {
                    mic.store(false, Ordering::Release);
                    shared_mic_cb.set(super::state::MicState::Off);
                    if let Some(ref s) = surf_mic {
                        s.set_mic_state(super::state::MicState::Off);
                        s.set_status(
                            SurfaceState::Failed,
                            "No model selected",
                            "Open Models to choose a model first.",
                        );
                    }
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_mic_on(false);
                        ui.set_mic_state("Off".into());
                        ui.set_mic_error_message(message.into());
                    }
                }
                MicToggleDecision::NeedsConsent => {
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_mic_error_message("".into());
                        ui.set_active_tab(MainTab::Home);
                        ui.set_show_voice_consent(true);
                        let _ = ui.show();
                    }
                }
                MicToggleDecision::TurnOn {
                    new_generation,
                    provider_id: _,
                    model_id: _,
                } => {
                    gen_mic.store(new_generation, Ordering::Release);
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_mic_error_message("".into());
                        ui.set_mic_state("Starting…".into());
                    }
                    let h = h_mic.clone();
                    let router_res = router_mic.clone();
                    let mic_res = mic.clone();
                    let sm_res = shared_mic_cb.clone();
                    let s_res = surf_mic.clone();
                    let w_res = ui_w.clone();
                    let toml_pf = toml_mic.clone();
                    let pid_pf = sel_pid.clone();
                    let mid_pf = sel_mid.clone();
                    let ep_pf = custom_ep.clone();
                    let stt_pf = stt_model.clone();
                    let dd_pf = dd_mic.clone();
                    rt_mic.spawn(async move {
                        // Recover cleanly if a previous Stop/pause left Owner in Paused/Terminated;
                        // otherwise `set_muted(false)` returns Ok(()) without starting `listen()`.
                        if let Ok(st) = h.status().await {
                            match st.state {
                                crate::control::SessionState::Paused => {
                                    let _ = h.resume().await;
                                }
                                crate::control::SessionState::Terminated => {
                                    let _ = h.reset_session().await;
                                }
                                _ => {}
                            }
                        }
                        let store = crate::config::LayeredCredentialsStore::new(
                            CredManStore::default(),
                            crate::config::EnvFileStore::new(dd_pf.join("env")),
                        );
                        let voice_config = app_config_for_ui_selection_with_voice(
                            &toml_pf,
                            pid_pf.as_deref(),
                            mid_pf.as_deref(),
                            ep_pf.as_deref(),
                            voice_local,
                            &stt_pf,
                            None,
                        )
                        .map(|mut cfg| {
                            if !voice_local {
                                attach_cloud_stt_fallback(&mut cfg, &store);
                            }
                            cfg
                        });
                        let preflight_err = preflight_voice_start(voice_config).await.err();
                        let preflight_failed = preflight_err.is_some();
                        let start: Result<(), String> = match preflight_err {
                            Some(err) => Err(err.to_string()),
                            None => h.set_muted(false).await.map_err(|e| e.to_string()),
                        };
                        match start {
                            Ok(()) => {
                                if !router_res.lock().unwrap().is_current(new_generation) {
                                    let _ = h.set_muted(true).await;
                                    return;
                                }
                                mic_res.store(true, Ordering::Release);
                                sm_res.set(super::state::MicState::Listening);
                                let diag_summary = h
                                    .audio_diagnostics()
                                    .map(|d| {
                                        format!(
                                            "device={:?} rate_hz={} ch={} peak_rms={:.4} dropped={} xruns={}",
                                            d.device_name,
                                            d.sample_rate_hz,
                                            d.channels,
                                            d.peak_rms,
                                            d.dropped_frames,
                                            d.xrun_count
                                        )
                                    })
                                    .unwrap_or_else(|| "audio_diagnostics=unavailable".into());
                                crate::models::speech::log_voice_debug(
                                    "mic_on",
                                    &format!("local_route={local_route} {route_tag} {diag_summary}"),
                                );
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ref s) = s_res {
                                        s.set_mic_state(super::state::MicState::Listening);
                                    }
                                    if let Some(ui) = w_res.upgrade() {
                                        ui.set_mic_on(true);
                                        ui.set_mic_state("Listening".into());
                                    }
                                });
                            }
                            Err(err) => {
                                let reverted = router_res
                                    .lock()
                                    .unwrap()
                                    .mark_mic_failed(new_generation);
                                if !reverted {
                                    return;
                                }
                                mic_res.store(false, Ordering::Release);
                                sm_res.set(super::state::MicState::Error);
                                let msg = if preflight_failed {
                                    format!("Could not start mic: {err}")
                                } else if h.is_brain_disabled() {
                                    let sel = router_res
                                        .lock()
                                        .unwrap()
                                        .active_selection()
                                        .map(|(p, m)| (p.to_string(), m.to_string()));
                                    if let Some((p, m)) = sel {
                                        format!(
                                            "{p} · {m} is selected, but isn't ready yet. Check its API key or sign-in in Models."
                                        )
                                    } else {
                                        crate::ui::main_vm::NO_MODEL_SELECTED_MIC_MSG.to_string()
                                    }
                                } else {
                                    format!("Could not start mic: {err}")
                                };
                                crate::models::speech::log_voice_debug(
                                    "mic_error",
                                    &format!("route={route_tag} err={msg}"),
                                );
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ref s) = s_res {
                                        s.set_mic_state(super::state::MicState::Error);
                                        s.set_status(
                                            SurfaceState::Failed,
                                            "Voice error",
                                            msg.as_str(),
                                        );
                                    }
                                    if let Some(ui) = w_res.upgrade() {
                                        ui.set_mic_on(false);
                                        ui.set_mic_state("Error".into());
                                        ui.set_mic_error_message(msg.into());
                                    }
                                });
                            }
                        }
                    });
                }
            }
        });
        let consent = voice_consent.clone();
        let router_allow = model_mic_router.clone();
        let ui_w = ui.as_weak();
        ui.on_allow_voice(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            if !(is_hook_active() && is_recent_physical_input(PHYSICAL_INPUT_WINDOW_MS)) {
                ui.set_key_feedback(
                    "Blocked: allowing voice needs a real click or keypress.".into(),
                );
                return;
            }
            if router_allow.lock().unwrap().active_selection().is_none() {
                ui.set_show_voice_consent(false);
                ui.set_mic_error_message(crate::ui::main_vm::NO_MODEL_SELECTED_MIC_MSG.into());
                return;
            }
            consent.store(true, Ordering::Release);
            ui.set_show_voice_consent(false);
            ui.invoke_toggle_mic();
        });
    }

    // Global Alt+A (open centered Pill with caret focused), Alt+S (stop), & Alt+Space (mic)!
    tlog("registering global hotkeys");
    #[cfg(windows)]
    {
        let surf_hk = surface.clone();
        let stop_hk = trigger_stop.clone();
        let mic_hk = ui.as_weak();
        if let Some(conflict) = start_global_hotkeys(
            &hotkey_label,
            stop_flag.clone(),
            move || {
                let (hwnd, title) = capture_external_foreground();
                if let Some(ref s) = surf_hk {
                    s.open_from_hotkey(hwnd, title);
                }
            },
            move || {
                stop_hk();
            },
            move || {
                let w = mic_hk.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.invoke_toggle_mic();
                    }
                });
            },
        ) {
            ui.set_key_feedback(conflict.into());
        }
    }

    // Tray event loop
    let tray_for_loop = tray.clone();
    let ui_w = ui.as_weak();
    #[cfg(windows)]
    let surf_tray = surface.clone();
    let stop_tray = stop_flag.clone();
    let tstop_tray = trigger_stop.clone();
    let tpause_tray = trigger_pause.clone();
    let tresume_tray = trigger_resume.clone();
    let tses_tray = apply_session_change.clone();
    let ss_tray = session_store.clone();
    let pr_tray = prefs.clone();
    let pp_tray = prefs_path.clone();
    let h_tray = host.clone();
    let rt_tray = runtime_handle.clone();
    let route_tray = current_route_label.clone();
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
                        PanelAction::OpenConsole => {
                            let w = ui_w.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    let _ = ui.show();
                                }
                            });
                        }
                        PanelAction::TogglePanel =>
                        {
                            #[cfg(windows)]
                            if let Some(ref s) = surf_tray {
                                let (hwnd, title) = capture_external_foreground();
                                s.open_from_hotkey(hwnd, title);
                            }
                        }
                        PanelAction::ToggleMute => {
                            let w = ui_w.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.invoke_toggle_mic();
                                }
                            });
                        }
                        PanelAction::NewSession => {
                            tses_tray(None);
                        }
                        PanelAction::SwitchSession(id) => {
                            tses_tray(Some(&id));
                        }
                        PanelAction::Pause => {
                            tpause_tray();
                        }
                        PanelAction::Resume => {
                            tresume_tray();
                        }
                        PanelAction::Stop => {
                            tstop_tray();
                        }
                        PanelAction::SwitchToAsk => {
                            let _ = store_ask_mode();
                            set_full_mode_indicator(false);
                            let next_style = {
                                let mut p = pr_tray.lock().unwrap();
                                if p.execution_style == "drive" {
                                    p.execution_style = "background".into();
                                    let _ = p.save_to(&pp_tray);
                                }
                                p.execution_style.clone()
                            };
                            let mode = execution_mode_for_style(&next_style);
                            let h = h_tray.clone();
                            rt_tray.spawn(async move {
                                let _ = h.set_permission_mode_ask().await;
                                let _ = h.set_execution_mode(mode).await;
                            });
                            let _ = tray_for_loop.update(build_quick_panel(
                                route_tray.lock().unwrap().clone(),
                                None,
                                &ss_tray.lock().unwrap(),
                            ));
                            let w = ui_w.clone();
                            #[cfg(windows)]
                            let sw = surf_tray.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_full_mode_active(false);
                                    ui.set_execution_style(next_style.into());
                                }
                                #[cfg(windows)]
                                if let Some(ref s) = sw {
                                    s.set_full(false);
                                }
                            });
                        }
                        PanelAction::Quit => {
                            stop_tray.store(true, Ordering::Relaxed);
                            #[cfg(windows)]
                            if let Some(ref s) = surf_tray {
                                s.quit();
                            }
                            tray_for_loop.shutdown();
                            let _ = slint::quit_event_loop();
                            break;
                        }
                        _ => {}
                    }
                }
            });
        });

    // Real Memory CRUD & export callbacks wired to %LOCALAPPDATA%\Aries\ui_memory.json
    let mem_s = memory_vm.clone();
    let ui_w = ui.as_weak();
    ui.on_memory_search_changed(move |q| {
        mem_s.borrow_mut().search_query = q.to_string();
        if let Some(ui) = ui_w.upgrade() {
            ui.set_memory_rows(ModelRc::new(VecModel::from(mem_s.borrow().visible_rows())));
        }
    });

    let mem_d = memory_vm.clone();
    let ui_w = ui.as_weak();
    ui.on_delete_memory(move |id| {
        mem_d.borrow_mut().request_delete(id.as_str());
        if let Some(ui) = ui_w.upgrade() {
            ui.set_pending_delete_id(id);
        }
    });

    let mem_c = memory_vm.clone();
    let ui_w = ui.as_weak();
    ui.on_cancel_delete_memory(move || {
        mem_c.borrow_mut().cancel_delete();
        if let Some(ui) = ui_w.upgrade() {
            ui.set_pending_delete_id("".into());
        }
    });

    let mem_cd = memory_vm.clone();
    let mp = memory_path.clone();
    let ui_w = ui.as_weak();
    ui.on_confirm_delete_memory(move |id| {
        let mut vm = mem_cd.borrow_mut();
        if vm.confirm_delete(id.as_str()) {
            let _ = vm.save_to_file(&mp);
        }
        if let Some(ui) = ui_w.upgrade() {
            ui.set_pending_delete_id("".into());
            ui.set_memory_rows(ModelRc::new(VecModel::from(vm.visible_rows())));
        }
    });

    let mem_ex = memory_vm.clone();
    let export_path = data_dir.join("memory_export.json");
    let ui_w = ui.as_weak();
    ui.on_export_memory(move || {
        let msg = match mem_ex.borrow().export_json(&export_path) {
            Ok(n) => format!(
                "Exported {n} memory entry(ies) to {}",
                export_path.display()
            ),
            Err(e) => format!("Export failed: {e}"),
        };
        if let Some(ui) = ui_w.upgrade() {
            ui.set_key_feedback(msg.into());
        }
    });

    // Activity filter buttons (All / Allowed / Blocked / 0 calls)
    {
        let aa = all_activity.clone();
        let af = current_activity_filter.clone();
        let ui_w = ui.as_weak();
        ui.on_set_activity_filter(move |filter| {
            let f = filter.to_string();
            *af.lock().unwrap() = f.clone();
            let filtered = filter_activity_rows(&aa.lock().unwrap(), &f);
            if let Some(ui) = ui_w.upgrade() {
                ui.set_activity_filter(filter);
                ui.set_activity_rows(ModelRc::new(VecModel::from(filtered)));
            }
        });
    }

    // Memory Edit (inline edit bar -> clears verified=false and saves ui_memory.json)
    {
        let mem_e = memory_vm.clone();
        let ui_w = ui.as_weak();
        ui.on_edit_memory(move |id| {
            let id_s = id.to_string();
            if id_s.starts_with("md:") {
                if let Some(ui) = ui_w.upgrade() {
                    ui.set_key_feedback(
                        "Notes from memory/*.md are read-only here; edit them directly or save new UI entries."
                            .into(),
                    );
                }
                return;
            }
            if let Some((phrase, summary)) = mem_e.borrow().get_entry(&id_s)
                && let Some(ui) = ui_w.upgrade()
            {
                ui.set_editing_memory_id(id);
                ui.set_edit_phrase_draft(phrase.into());
                ui.set_edit_summary_draft(summary.into());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_cancel_edit_memory(move || {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_editing_memory_id("".into());
            }
        });
    }
    {
        let mem_se = memory_vm.clone();
        let mp = memory_path.clone();
        let ui_w = ui.as_weak();
        ui.on_save_edit_memory(move |id, phrase, summary| {
            let mut vm = mem_se.borrow_mut();
            let res = vm.edit_entry(id.as_str(), phrase.as_str(), summary.as_str());
            if let Some(ui) = ui_w.upgrade() {
                match res {
                    Ok(()) => {
                        let _ = vm.save_to_file(&mp);
                        ui.set_editing_memory_id("".into());
                        ui.set_memory_rows(ModelRc::new(VecModel::from(vm.visible_rows())));
                        ui.set_key_feedback(
                            "Updated entry and cleared Verified status (must re-verify before reuse)."
                                .into(),
                        );
                    }
                    Err(msg) => ui.set_key_feedback(msg.into()),
                }
            }
        });
    }

    // Helper: refresh live Provider Quota card from telemetry/usage-*.jsonl off UI thread.
    let refresh_quota = {
        let dd = data_dir.clone();
        let toml_q = toml_text.clone();
        let router_q = model_mic_router.clone();
        let ui_q = ui.as_weak();
        Arc::new(move || {
            let sel = router_q
                .lock()
                .unwrap()
                .active_selection()
                .map(|(p, m)| (p.to_string(), m.to_string()));
            let Some((pid, model_id)) = sel else {
                if let Some(u) = ui_q.upgrade() {
                    u.set_quota_provider_label("No model selected".into());
                    u.set_quota_model_label("—".into());
                    u.set_quota_requests_label("0".into());
                    u.set_quota_tokens_label("0".into());
                    u.set_quota_cost_label("$0.00".into());
                    u.set_quota_limits_label("—".into());
                    u.set_quota_status_note("Choose a model in Models to see usage.".into());
                    u.set_quota_rpd_fraction(0.0);
                    u.set_quota_has_cap(false);
                    u.set_quota_has_external_url(false);
                }
                return;
            };
            let dd_bg = dd.clone();
            let toml_bg = toml_q.clone();
            let w = ui_q.clone();
            thread::spawn(move || {
                let snap = crate::ui::quota_vm::load_provider_quota_from_dir(
                    &dd_bg, &toml_bg, &pid, &model_id,
                );
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_quota_provider_label(snap.provider_label.as_str().into());
                        u.set_quota_model_label(snap.model_id.as_str().into());
                        u.set_quota_requests_label(snap.requests_label().into());
                        u.set_quota_tokens_label(snap.tokens_label().into());
                        u.set_quota_cost_label(snap.cost_label.as_str().into());
                        u.set_quota_limits_label(snap.limits_label().into());
                        u.set_quota_status_note(snap.status_note.as_str().into());
                        u.set_quota_rpd_fraction(snap.rpd_fraction);
                        u.set_quota_has_cap(snap.rpd_limit.is_some());
                        u.set_quota_has_external_url(snap.has_external_usage_url);
                    }
                });
            });
        })
    };
    refresh_quota();
    {
        let rq = refresh_quota.clone();
        ui.on_refresh_quota(move || rq());
    }

    // Helper: rebuild unified provider rows from cached key/Codex status (no extra blocking).
    let refresh_provider_rows = {
        let toml_r = toml_text.clone();
        let router_r = model_mic_router.clone();
        let cx_stat = codex_status_cache.clone();
        let cx_models = siwc_models_cache.clone();
        let hpr_r = has_provider_ready.clone();
        let ui_r = ui.as_weak();
        Arc::new(move || {
            let sel = router_r
                .lock()
                .unwrap()
                .active_selection()
                .map(|(p, m)| (p.to_string(), m.to_string()));
            let (codex_signed_in, codex_status) = cx_stat.lock().unwrap().clone();
            let live_models = cx_models.lock().unwrap().clone();
            let rows = build_provider_rows_unified(
                &toml_r,
                sel.as_ref().map(|(p, _)| p.as_str()),
                sel.as_ref().map(|(_, m)| m.as_str()),
                codex_signed_in,
                &codex_status,
                &live_models,
            );
            let ready = rows
                .iter()
                .any(|p| p.key_configured || p.is_local || p.auth_ready);
            hpr_r.store(ready, Ordering::Release);
            if let Some(u) = ui_r.upgrade() {
                u.set_providers(ModelRc::new(VecModel::from(rows)));
                u.set_needs_setup(!ready);
            }
        })
    };

    // Unified single-selection applier: updates UiPreferences, ModelMicRouter, UI, surface,
    // tray label, quota card, and hot-swaps the live ModelBundle in ControlHandle off UI thread.
    let apply_model_selection = {
        let toml_sel = toml_text.clone();
        let ap_sel = active_provider_id.clone();
        let pr_sel = prefs.clone();
        let pp_sel = prefs_path.clone();
        let router_sel = model_mic_router.clone();
        let route_lbl = current_route_label.clone();
        let gen_sel = mic_generation.clone();
        let mic_sel = mic_on.clone();
        let sm_sel = shared_mic.clone();
        let tsf_sel = task_stop_flag.clone();
        let at_sel = active_task.clone();
        let h_sel = host.clone();
        let rt_sel = runtime_handle.clone();
        let dd_sel = data_dir.clone();
        let tray_sel = tray.clone();
        let ss_sel = session_store.clone();
        let ui_w = ui.as_weak();
        let rq_sel = refresh_quota.clone();
        let rpr_sel = refresh_provider_rows.clone();
        #[cfg(windows)]
        let surf_sel = surface.clone();
        Arc::new(
            move |next: Option<(String, String)>, feedback_override: Option<String>| {
                let effects = router_sel.lock().unwrap().set_selection(
                    next.as_ref().map(|(p, _)| p.as_str()),
                    next.as_ref().map(|(_, m)| m.as_str()),
                );
                let active_p = effects.active_provider.clone();
                let active_m = effects.active_model.clone();
                gen_sel.store(effects.new_generation, Ordering::Release);
                *ap_sel.lock().unwrap() = active_p.clone().unwrap_or_default();

                let (custom_ep, auto_disconnected_local_stt) = {
                    let mut p = pr_sel.lock().unwrap();
                    match (&active_p, &active_m) {
                        (Some(pid), Some(mid)) => {
                            p.select_model(pid, mid);
                        }
                        _ => {
                            p.clear_selection();
                        }
                    }
                    let ep = p.custom_endpoint.trim().to_string();
                    let ep_opt = (!ep.is_empty()).then_some(ep);
                    let native_voice_selected = active_p.as_deref().is_some_and(|pid| {
                        !is_local_ui_provider(&toml_sel, pid, ep_opt.as_deref())
                            && provider_supports_native_voice(&toml_sel, Some(pid))
                    });
                    let disconnected = if native_voice_selected && p.voice_stays_local {
                        p.voice_stays_local = false;
                        true
                    } else {
                        false
                    };
                    let _ = p.save_to(&pp_sel);
                    (ep_opt, disconnected)
                };

                let (disp_pid, disp_pname, disp_model, disp_local) =
                    crate::ui::main_vm::format_selected_provider_display(
                        &toml_sel,
                        active_p.as_deref(),
                        active_m.as_deref(),
                    );
                *route_lbl.lock().unwrap() = (!disp_pname.is_empty()).then(|| disp_pname.clone());
                let _ = tray_sel.update(build_quick_panel(
                    (!disp_pname.is_empty()).then(|| disp_pname.clone()),
                    None,
                    &ss_sel.lock().unwrap(),
                ));

                if effects.cancel_in_flight {
                    tsf_sel.store(true, Ordering::Release);
                    at_sel.store(false, Ordering::Release);
                }
                if effects.stop_mic {
                    mic_sel.store(false, Ordering::Release);
                    sm_sel.set(super::state::MicState::Off);
                }

                if let Some(ui) = ui_w.upgrade() {
                    ui.set_active_provider_id(disp_pid.as_str().into());
                    ui.set_active_provider(disp_pname.as_str().into());
                    ui.set_active_model(disp_model.as_str().into());
                    ui.set_active_is_local(disp_local);
                    ui.set_use_chatgpt_plan(disp_pid == "chatgpt");
                    if disp_pid == "chatgpt" {
                        ui.set_siwc_selected_model(disp_model.as_str().into());
                    } else {
                        ui.set_siwc_selected_model("".into());
                    }
                    if effects.stop_mic {
                        ui.set_mic_on(false);
                        ui.set_mic_state("Off".into());
                        ui.set_mic_error_message(
                            crate::ui::main_vm::NO_MODEL_SELECTED_MIC_MSG.into(),
                        );
                    } else if !disp_pid.is_empty() {
                        ui.set_mic_error_message("".into());
                    }
                    if auto_disconnected_local_stt {
                        ui.set_voice_stays_local(false);
                        ui.set_stt_feedback(
                        "Local STT disconnected automatically (selected model has built-in voice)."
                            .into(),
                    );
                        ui.set_local_stt_models(ModelRc::new(VecModel::from(
                            build_local_stt_rows("", None),
                        )));
                    }
                    let fb = feedback_override.unwrap_or_else(|| {
                        if disp_pid.is_empty() {
                            "Model deselected. Choose a model in Models before using the mic."
                                .to_string()
                        } else {
                            format!("Active model set to {disp_pname} · {disp_model}.")
                        }
                    });
                    ui.set_key_feedback(fb.into());
                }
                #[cfg(windows)]
                if let Some(ref s) = surf_sel {
                    s.set_model(disp_model.clone(), disp_local);
                    if effects.stop_mic {
                        s.set_mic_state(super::state::MicState::Off);
                        s.set_status(
                            SurfaceState::Idle,
                            "No model selected",
                            "Open Models to choose a model first.",
                        );
                    }
                }
                rpr_sel();
                rq_sel();

                // Build & install the replacement ModelBundle off the UI thread.
                let target_gen = effects.new_generation;
                let restart_mic = effects.restart_mic_on_new_model;
                let stop_mic_now = effects.stop_mic;
                let (voice_local, stt_model) = {
                    let p = pr_sel.lock().unwrap();
                    (p.voice_stays_local, p.local_stt_model.clone())
                };
                let toml_bg = toml_sel.clone();
                let dd_bg = dd_sel.clone();
                let h_bg = h_sel.clone();
                let rt_bg = rt_sel.clone();
                let router_bg = router_sel.clone();
                let mic_bg = mic_sel.clone();
                let sm_bg = sm_sel.clone();
                let w_bg = ui_w.clone();
                #[cfg(windows)]
                let s_bg = surf_sel.clone();
                rt_bg.spawn(async move {
                    let store = crate::config::LayeredCredentialsStore::new(
                        CredManStore::default(),
                        crate::config::EnvFileStore::new(dd_bg.join("env")),
                    );
                    let build_res = build_models_for_ui_selection_with_voice_checked(
                        &toml_bg,
                        active_p.as_deref(),
                        active_m.as_deref(),
                        custom_ep.as_deref(),
                        UiVoiceRouteOptions {
                            voice_stays_local: voice_local,
                            local_stt_model: &stt_model,
                            local_stt_endpoint_override: None,
                        },
                        &store,
                    )
                    .await;
                    if !router_bg.lock().unwrap().is_current(target_gen) {
                        return;
                    }
                    match build_res {
                        Ok(UiVoiceBuild {
                            bundle,
                            speech_notice,
                        }) => {
                            let is_none = active_p.is_none();
                            if stop_mic_now || is_none {
                                let _ = h_bg.set_muted(true).await;
                            }
                            if !router_bg.lock().unwrap().is_current(target_gen) {
                                return;
                            }
                            if let Err(err) = h_bg.replace_models(bundle).await {
                                let msg = format!("Could not apply selected model: {err}");
                                tracing::warn!(error = %err, "replace_models failed");
                                crate::models::speech::log_voice_debug(
                                    "replace_models_error",
                                    &msg,
                                );
                                let _ = slint::invoke_from_event_loop(move || {
                                    #[cfg(windows)]
                                    if let Some(ref s) = s_bg {
                                        s.set_status(
                                            SurfaceState::Failed,
                                            "Model error",
                                            msg.as_str(),
                                        );
                                    }
                                    if let Some(u) = w_bg.upgrade() {
                                        u.set_key_feedback(msg.into());
                                    }
                                });
                                return;
                            }
                            if let Some(notice) = speech_notice {
                                let w_notice = w_bg.clone();
                                let notice_for_mic = notice.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(u) = w_notice.upgrade() {
                                        u.set_stt_feedback(notice.clone().into());
                                        u.set_mic_error_message(notice_for_mic.into());
                                    }
                                });
                            }
                            if restart_mic
                                && router_bg.lock().unwrap().is_current(target_gen)
                                && let Err(err) = h_bg.set_muted(false).await
                                && router_bg.lock().unwrap().mark_mic_failed(target_gen)
                            {
                                mic_bg.store(false, Ordering::Release);
                                sm_bg.set(super::state::MicState::Off);
                                let msg =
                                    format!("Switched model, but mic could not restart: {err}");
                                let _ = slint::invoke_from_event_loop(move || {
                                    #[cfg(windows)]
                                    if let Some(ref s) = s_bg {
                                        s.set_mic_state(super::state::MicState::Off);
                                    }
                                    if let Some(u) = w_bg.upgrade() {
                                        u.set_mic_on(false);
                                        u.set_mic_state("Off".into());
                                        u.set_mic_error_message(msg.into());
                                    }
                                });
                            }
                        }
                        Err(err) => {
                            let disabled = crate::models::routing::disabled_models().ok();
                            let msg = format!("Model selected, but not ready to run: {err}");
                            let failed_mic = restart_mic
                                && router_bg.lock().unwrap().mark_mic_failed(target_gen);
                            if failed_mic {
                                mic_bg.store(false, Ordering::Release);
                                sm_bg.set(super::state::MicState::Off);
                            }
                            if router_bg.lock().unwrap().is_current(target_gen) {
                                let _ = h_bg.set_muted(true).await;
                                if router_bg.lock().unwrap().is_current(target_gen)
                                    && let Some(b) = disabled
                                {
                                    let _ = h_bg.replace_models(b).await;
                                }
                            }
                            let _ = slint::invoke_from_event_loop(move || {
                                #[cfg(windows)]
                                if failed_mic && let Some(ref s) = s_bg {
                                    s.set_mic_state(super::state::MicState::Off);
                                }
                                if let Some(u) = w_bg.upgrade() {
                                    u.set_key_feedback(msg.clone().into());
                                    if failed_mic {
                                        u.set_mic_on(false);
                                        u.set_mic_state("Off".into());
                                        u.set_mic_error_message(msg.into());
                                    }
                                }
                            });
                        }
                    }
                });
            },
        )
    };

    // Global atomic model toggle (click selected model to deselect to None; click another to switch).
    {
        let router_t = model_mic_router.clone();
        let apply_t = apply_model_selection.clone();
        ui.on_toggle_model(move |provider_id, model_id| {
            let pid = provider_id.trim().to_string();
            let mid = model_id.trim().to_string();
            let already = router_t
                .lock()
                .unwrap()
                .active_selection()
                .is_some_and(|(p, m)| p == pid && m == mid);
            if already || pid.is_empty() || mid.is_empty() {
                apply_t(None, None);
            } else {
                apply_t(Some((pid, mid)), None);
            }
        });
    }

    // Explicit global deselect.
    {
        let apply_c = apply_model_selection.clone();
        ui.on_clear_model_selection(move || {
            apply_c(None, None);
        });
    }

    // Open API Keys & Advanced targeting a provider WITHOUT changing active model selection.
    {
        let toml_mk = toml_text.clone();
        let ui_mk = ui.as_weak();
        ui.on_manage_provider_key(move |provider_id| {
            let pid = provider_id.trim().to_string();
            let (pname, _, _) = provider_meta(&toml_mk, &pid);
            if let Some(u) = ui_mk.upgrade() {
                u.set_key_target_provider_id(pid.into());
                u.set_key_target_provider_name(pname.into());
                u.set_models_sub_tab(2);
            }
        });
    }

    // Backward-compatible provider selector delegates to unified single-selection applier.
    {
        let toml_sel = toml_text.clone();
        let router_sel = model_mic_router.clone();
        let cx_models = siwc_models_cache.clone();
        let apply_sel = apply_model_selection.clone();
        ui.on_select_provider(move |provider_id| {
            let id = provider_id.trim().to_string();
            if id.is_empty() {
                apply_sel(None, None);
                return;
            }
            let default_model = if id == "chatgpt_siwc" {
                cx_models
                    .lock()
                    .unwrap()
                    .first()
                    .map(|(m, _)| m.clone())
                    .unwrap_or_else(|| DEFAULT_CHATGPT_MODEL.to_string())
            } else {
                reconcile_provider_and_model(&toml_sel, &id, None, None)
            };
            if default_model.is_empty() {
                apply_sel(None, None);
                return;
            }
            let already = router_sel
                .lock()
                .unwrap()
                .active_selection()
                .is_some_and(|(p, m)| p == id && m == default_model);
            if already {
                apply_sel(None, None);
            } else {
                apply_sel(Some((id, default_model)), None);
            }
        });
    }

    // Save/remove API key in real Windows Credential Manager (off UI thread, never changes active selection!).
    let toml_save = toml_text.clone();
    let ui_w = ui.as_weak();
    let router_save = model_mic_router.clone();
    let cx_stat_save = codex_status_cache.clone();
    let cx_models_save = siwc_models_cache.clone();
    let hpr_save = has_provider_ready.clone();
    let h_save = host.clone();
    let rt_save = runtime_handle.clone();
    let dd_save = data_dir.clone();
    let pr_save = prefs.clone();
    ui.on_save_provider_key(move |provider, raw_key| {
        let toml_c = toml_save.clone();
        let pid = provider.to_string();
        let raw = raw_key.to_string();
        let w = ui_w.clone();
        let router_s = router_save.clone();
        let cx_stat_s = cx_stat_save.clone();
        let cx_models_s = cx_models_save.clone();
        let hpr_s = hpr_save.clone();
        let h_s = h_save.clone();
        let rt_s = rt_save.clone();
        let dd_s = dd_save.clone();
        let pr_s = pr_save.clone();
        thread::spawn(move || {
            let cred_name = provider_base_url(&toml_c, &pid)
                .and_then(|(_, c)| c)
                .unwrap_or_else(|| format!("{}_API_KEY", pid.to_ascii_uppercase()));
            let store = CredManStore::default();
            let msg = match save_provider_key(&store, &pid, &cred_name, &raw) {
                KeyOpResult::Saved { masked, .. } => {
                    invalidate_key_status_cache(&cred_name);
                    format!("Saved for {pid}: {masked}")
                }
                KeyOpResult::Rejected(r) => r.to_string(),
                KeyOpResult::Failed(e) => e,
                KeyOpResult::Removed { .. } => "Removed".into(),
            };
            let active_sel = router_s
                .lock()
                .unwrap()
                .active_selection()
                .map(|(p, m)| (p.to_string(), m.to_string()));
            let same_active = active_sel.as_ref().is_some_and(|(p, _)| p == &pid);
            if same_active && let Some((ap, am)) = active_sel.clone() {
                let (custom_ep, voice_local, stt_model) = {
                    let p = pr_s.lock().unwrap();
                    let ep = p.custom_endpoint.trim().to_string();
                    (
                        (!ep.is_empty()).then_some(ep),
                        p.voice_stays_local,
                        p.local_stt_model.clone(),
                    )
                };
                let layered = crate::config::LayeredCredentialsStore::new(
                    CredManStore::default(),
                    crate::config::EnvFileStore::new(dd_s.join("env")),
                );
                let toml_b = toml_c.clone();
                let h_b = h_s.clone();
                let w_b = w.clone();
                rt_s.spawn(async move {
                    match build_models_for_ui_selection_with_voice_checked(
                        &toml_b,
                        Some(&ap),
                        Some(&am),
                        custom_ep.as_deref(),
                        UiVoiceRouteOptions {
                            voice_stays_local: voice_local,
                            local_stt_model: &stt_model,
                            local_stt_endpoint_override: None,
                        },
                        &layered,
                    )
                    .await
                    {
                        Ok(build) => {
                            let _ = h_b.replace_models(build.bundle).await;
                            if let Some(notice) = build.speech_notice {
                                let notice_for_mic = notice.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = w_b.upgrade() {
                                        ui.set_stt_feedback(notice.clone().into());
                                        ui.set_mic_error_message(notice_for_mic.into());
                                    }
                                });
                            }
                        }
                        Err(err) => {
                            let msg = format!("Voice route error: {err}");
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w_b.upgrade() {
                                    ui.set_stt_feedback(msg.into());
                                }
                            });
                        }
                    }
                });
            }
            let _ = slint::invoke_from_event_loop(move || {
                let (codex_signed_in, codex_status) = cx_stat_s.lock().unwrap().clone();
                let live_models = cx_models_s.lock().unwrap().clone();
                let rows = build_provider_rows_unified(
                    &toml_c,
                    active_sel.as_ref().map(|(p, _)| p.as_str()),
                    active_sel.as_ref().map(|(_, m)| m.as_str()),
                    codex_signed_in,
                    &codex_status,
                    &live_models,
                );
                let ready = rows
                    .iter()
                    .any(|p| p.key_configured || p.is_local || p.auth_ready);
                hpr_s.store(ready, Ordering::Release);
                if let Some(ui) = w.upgrade() {
                    ui.set_key_feedback(msg.into());
                    ui.set_providers(ModelRc::new(VecModel::from(rows)));
                    ui.set_needs_setup(!ready);
                }
            });
        });
    });

    let toml_rm = toml_text.clone();
    let ui_w = ui.as_weak();
    let router_rm = model_mic_router.clone();
    let mic_rm = mic_on.clone();
    let sm_rm = shared_mic.clone();
    let cx_stat_rm = codex_status_cache.clone();
    let cx_models_rm = siwc_models_cache.clone();
    let hpr_rm = has_provider_ready.clone();
    let h_rm = host.clone();
    let rt_rm = runtime_handle.clone();
    #[cfg(windows)]
    let surf_rm = surface.clone();
    ui.on_remove_provider_key(move |provider| {
        let toml_c = toml_rm.clone();
        let pid = provider.to_string();
        let w = ui_w.clone();
        let router_r = router_rm.clone();
        let mic_r = mic_rm.clone();
        let sm_r = sm_rm.clone();
        let cx_stat_r = cx_stat_rm.clone();
        let cx_models_r = cx_models_rm.clone();
        let hpr_r = hpr_rm.clone();
        let h_r = h_rm.clone();
        let rt_r = rt_rm.clone();
        #[cfg(windows)]
        let s_r = surf_rm.clone();
        thread::spawn(move || {
            let cred_name = provider_base_url(&toml_c, &pid)
                .and_then(|(_, c)| c)
                .unwrap_or_else(|| format!("{}_API_KEY", pid.to_ascii_uppercase()));
            let store = CredManStore::default();
            let msg = match remove_provider_key(&store, &pid, &cred_name) {
                KeyOpResult::Removed { .. } => {
                    invalidate_key_status_cache(&cred_name);
                    format!("Removed {pid} key from Credential Manager.")
                }
                KeyOpResult::Failed(e) => e,
                _ => "Done.".into(),
            };
            let active_sel = router_r
                .lock()
                .unwrap()
                .active_selection()
                .map(|(p, m)| (p.to_string(), m.to_string()));
            let same_active = active_sel.as_ref().is_some_and(|(p, _)| p == &pid);
            if same_active && let Ok(disabled) = crate::models::routing::disabled_models() {
                let _ = router_r.lock().unwrap().mark_mic_stopped();
                mic_r.store(false, Ordering::Release);
                sm_r.set(super::state::MicState::Off);
                rt_r.spawn(async move {
                    let _ = h_r.set_muted(true).await;
                    let _ = h_r.replace_models(disabled).await;
                });
            }
            let _ = slint::invoke_from_event_loop(move || {
                let (codex_signed_in, codex_status) = cx_stat_r.lock().unwrap().clone();
                let live_models = cx_models_r.lock().unwrap().clone();
                let rows = build_provider_rows_unified(
                    &toml_c,
                    active_sel.as_ref().map(|(p, _)| p.as_str()),
                    active_sel.as_ref().map(|(_, m)| m.as_str()),
                    codex_signed_in,
                    &codex_status,
                    &live_models,
                );
                let ready = rows
                    .iter()
                    .any(|p| p.key_configured || p.is_local || p.auth_ready);
                hpr_r.store(ready, Ordering::Release);
                #[cfg(windows)]
                if same_active && let Some(ref s) = s_r {
                    s.set_mic_state(super::state::MicState::Off);
                }
                if let Some(ui) = w.upgrade() {
                    ui.set_key_feedback(msg.into());
                    ui.set_providers(ModelRc::new(VecModel::from(rows)));
                    ui.set_needs_setup(!ready);
                    if same_active {
                        ui.set_mic_on(false);
                        ui.set_mic_state("Off".into());
                    }
                }
            });
        });
    });

    // Real authenticated API-key test off the UI thread.
    let toml_test = toml_text.clone();
    let ui_w = ui.as_weak();
    ui.on_test_provider(move |provider_id| {
        let id = provider_id.to_string();
        let toml_c = toml_test.clone();
        let w = ui_w.clone();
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

    // Theme toggle + persist (synced to floating surface).
    let ui_w = ui.as_weak();
    #[cfg(windows)]
    let surf_th = surface.clone();
    let pr = prefs.clone();
    let pp = prefs_path.clone();
    ui.on_toggle_theme(move || {
        if let Some(ui) = ui_w.upgrade() {
            let dark = !ui.get_dark_mode();
            ui.set_dark_mode(dark);
            ui.set_theme_choice(theme_choice_label(Some(dark)).into());
            #[cfg(windows)]
            if let Some(ref s) = surf_th {
                s.set_dark(dark);
            }
            let mut p = pr.lock().unwrap();
            p.dark_mode_override = Some(dark);
            let _ = p.save_to(&pp);
        }
    });

    // "What interrupts Aries" toggles (saved to ui_state.json, applied live to physical_gate & control plane).
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let h_i = host.clone();
        let rt_i = runtime_handle.clone();
        ui.on_toggle_mouse_pauses(move || {
            let (mouse, keyboard) = {
                let mut p = pr.lock().unwrap();
                p.mouse_pauses = !p.mouse_pauses;
                let _ = p.save_to(&pp);
                (p.mouse_pauses, p.keyboard_pauses)
            };
            crate::control::physical_gate::set_pause_settings(mouse, keyboard);
            let h = h_i.clone();
            rt_i.spawn(async move {
                let _ = h.set_interrupt_prefs(mouse, keyboard).await;
            });
            if let Some(u) = ui_w.upgrade() {
                u.set_mouse_pauses(mouse);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let h_i = host.clone();
        let rt_i = runtime_handle.clone();
        ui.on_toggle_keyboard_pauses(move || {
            let (mouse, keyboard) = {
                let mut p = pr.lock().unwrap();
                p.keyboard_pauses = !p.keyboard_pauses;
                let _ = p.save_to(&pp);
                (p.mouse_pauses, p.keyboard_pauses)
            };
            crate::control::physical_gate::set_pause_settings(mouse, keyboard);
            let h = h_i.clone();
            rt_i.spawn(async move {
                let _ = h.set_interrupt_prefs(mouse, keyboard).await;
            });
            if let Some(u) = ui_w.upgrade() {
                u.set_keyboard_pauses(keyboard);
            }
        });
    }

    // Hosted-screenshot consent toggle in Settings
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_screenshot_consent(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                let new_val = !p.hosted_screenshot_consent.unwrap_or(false);
                p.hosted_screenshot_consent = Some(new_val);
                let _ = p.save_to(&pp);
                new_val
            };
            set_hosted_screenshot_consent(Some(next));
            if let Some(ui) = ui_w.upgrade() {
                ui.set_screenshot_consent_label(consent_status_label(Some(next)).into());
            }
        });
    }

    // Switch back to Ask (always allowed).
    let ui_w = ui.as_weak();
    #[cfg(windows)]
    let surf_ask = surface.clone();
    let tray_ask = tray.clone();
    let pr_ask = prefs.clone();
    let pp_ask = prefs_path.clone();
    let h_ask = host.clone();
    let rt_ask = runtime_handle.clone();
    let ss_ask = session_store.clone();
    let route_ask = current_route_label.clone();
    ui.on_switch_to_ask(move || {
        let _ = store_ask_mode();
        set_full_mode_indicator(false);
        let next_style = {
            let mut p = pr_ask.lock().unwrap();
            if p.execution_style == "drive" {
                p.execution_style = "background".into();
                let _ = p.save_to(&pp_ask);
            }
            p.execution_style.clone()
        };
        let mode = execution_mode_for_style(&next_style);
        let h = h_ask.clone();
        rt_ask.spawn(async move {
            let _ = h.set_permission_mode_ask().await;
            let _ = h.set_execution_mode(mode).await;
        });
        let _ = tray_ask.update(build_quick_panel(
            route_ask.lock().unwrap().clone(),
            None,
            &ss_ask.lock().unwrap(),
        ));
        if let Some(ui) = ui_w.upgrade() {
            ui.set_full_mode_active(false);
            ui.set_execution_style(next_style.into());
            ui.set_key_feedback("Switched back to Ask mode.".into());
        }
        #[cfg(windows)]
        if let Some(ref s) = surf_ask {
            s.set_full(false);
        }
    });

    // Session callbacks in MainWindow
    {
        let tses = apply_session_change.clone();
        ui.on_new_session(move || tses(None));
    }
    {
        let tses = apply_session_change.clone();
        ui.on_switch_session(move |id| tses(Some(id.as_str())));
    }
    {
        let ss = session_store.clone();
        let sp = sessions_path.clone();
        let h_d = host.clone();
        let rt_d = runtime_handle.clone();
        let ov_d = overlay_bridge.clone();
        let at = active_task.clone();
        let tsf = task_stop_flag.clone();
        let mp = manual_paused.clone();
        let mic_d = mic_on.clone();
        let shared_mic_d = shared_mic.clone();
        let gen_d = mic_generation.clone();
        let router_d = model_mic_router.clone();
        let ac_d = active_confirm.clone();
        let tray_d = tray.clone();
        let route_d = current_route_label.clone();
        let ui_w = ui.as_weak();
        #[cfg(windows)]
        let surf_d = surface.clone();
        ui.on_delete_session(move |id| {
            let target_id = id.to_string();
            let (deleted_active, active_id, title, rows, last_reply) = {
                let mut store = ss.lock().unwrap();
                let was_active = store.active_id() == target_id;
                if !store.delete_session(&target_id) {
                    return;
                }
                if let Err(e) = store.save_to(&sp) {
                    tracing::warn!(error = %e, path = %sp.display(), "failed to save sessions.json after delete");
                }
                (
                    was_active,
                    store.active_id().to_string(),
                    store.active_title().to_string(),
                    session_rows_from_store(&store),
                    store.last_assistant_reply().unwrap_or("").to_string(),
                )
            };
            if deleted_active {
                let next_gen = router_d.lock().unwrap().mark_mic_stopped();
                gen_d.store(next_gen, Ordering::Release);
                mic_d.store(false, Ordering::Release);
                shared_mic_d.set(super::state::MicState::Off);
                mp.store(false, Ordering::Release);
                super::executor::set_manual_paused(false);
                tsf.store(true, Ordering::Release);
                at.store(false, Ordering::Release);
                let pending = ac_d.lock().unwrap().take();
                if let Some(pending) = pending {
                    pending.reject(|rid| ov_d.cancel_review(rid));
                }
                let h = h_d.clone();
                rt_d.spawn(async move {
                    let _ = h.reset_session().await;
                });
            }
            let _ = tray_d.update(build_quick_panel(
                route_d.lock().unwrap().clone(),
                Some(crate::control::SessionState::Ready),
                &ss.lock().unwrap(),
            ));
            if let Some(u) = ui_w.upgrade() {
                u.set_active_session_id(active_id.into());
                u.set_active_session_title(title.clone().into());
                u.set_session_rows(ModelRc::new(VecModel::from(rows)));
                if deleted_active {
                    u.set_answer_text(last_reply.into());
                    u.set_answer_is_error(false);
                    u.set_status_label("Ready".into());
                    u.set_mic_on(false);
                    u.set_mic_state("Off".into());
                }
            }
            #[cfg(windows)]
            if deleted_active {
                PendingAction::if_idle(&ac_d, || {
                    if let Some(ref s) = surf_d {
                        s.set_confirm(None);
                        s.set_reply(None);
                        s.set_mic_state(super::state::MicState::Off);
                        s.set_session_label(title);
                        s.set_status(SurfaceState::Idle, "Ready", "");
                    }
                });
            }
        });
    }
    {
        let ss = session_store.clone();
        let sp = sessions_path.clone();
        let tray_r = tray.clone();
        let route_r = current_route_label.clone();
        let ui_w = ui.as_weak();
        #[cfg(windows)]
        let surf_r = surface.clone();
        ui.on_rename_session(move |id, new_title| {
            let (active_title, rows) = {
                let mut store = ss.lock().unwrap();
                if !store.rename_session(id.as_str(), new_title.as_str()) {
                    return;
                }
                if let Err(e) = store.save_to(&sp) {
                    tracing::warn!(error = %e, path = %sp.display(), "failed to save sessions.json after rename");
                }
                (store.active_title().to_string(), session_rows_from_store(&store))
            };
            let _ = tray_r.update(build_quick_panel(
                route_r.lock().unwrap().clone(),
                Some(crate::control::SessionState::Ready),
                &ss.lock().unwrap(),
            ));
            if let Some(u) = ui_w.upgrade() {
                u.set_active_session_title(active_title.clone().into());
                u.set_session_rows(ModelRc::new(VecModel::from(rows)));
            }
            #[cfg(windows)]
            if let Some(ref s) = surf_r {
                s.set_session_label(active_title);
            }
        });
    }
    {
        let ss = session_store.clone();
        let sp = sessions_path.clone();
        let h_c = host.clone();
        let rt_c = runtime_handle.clone();
        let ov_c = overlay_bridge.clone();
        let at = active_task.clone();
        let tsf = task_stop_flag.clone();
        let mp = manual_paused.clone();
        let mic_c = mic_on.clone();
        let shared_mic_c = shared_mic.clone();
        let gen_c = mic_generation.clone();
        let router_c = model_mic_router.clone();
        let ac_c = active_confirm.clone();
        let tray_c = tray.clone();
        let route_c = current_route_label.clone();
        let ui_w = ui.as_weak();
        #[cfg(windows)]
        let surf_c = surface.clone();
        ui.on_clear_session(move || {
            let (title, rows) = {
                let mut store = ss.lock().unwrap();
                store.clear_active();
                if let Err(e) = store.save_to(&sp) {
                    tracing::warn!(error = %e, path = %sp.display(), "failed to save sessions.json after clear");
                }
                (store.active_title().to_string(), session_rows_from_store(&store))
            };
            let next_gen = router_c.lock().unwrap().mark_mic_stopped();
            gen_c.store(next_gen, Ordering::Release);
            mic_c.store(false, Ordering::Release);
            shared_mic_c.set(super::state::MicState::Off);
            mp.store(false, Ordering::Release);
            super::executor::set_manual_paused(false);
            tsf.store(true, Ordering::Release);
            at.store(false, Ordering::Release);
            let pending = ac_c.lock().unwrap().take();
            if let Some(pending) = pending {
                pending.reject(|rid| ov_c.cancel_review(rid));
            }
            let h = h_c.clone();
            rt_c.spawn(async move {
                let _ = h.reset_session().await;
            });
            let _ = tray_c.update(build_quick_panel(
                route_c.lock().unwrap().clone(),
                Some(crate::control::SessionState::Ready),
                &ss.lock().unwrap(),
            ));
            if let Some(u) = ui_w.upgrade() {
                u.set_active_session_title(title.clone().into());
                u.set_session_rows(ModelRc::new(VecModel::from(rows)));
                u.set_answer_text("".into());
                u.set_answer_is_error(false);
                u.set_status_label("Ready".into());
                u.set_mic_on(false);
                u.set_mic_state("Off".into());
            }
            PendingAction::if_idle(&ac_c, || {
                #[cfg(windows)]
                if let Some(ref s) = surf_c {
                    s.set_confirm(None);
                    s.set_reply(None);
                    s.set_mic_state(super::state::MicState::Off);
                    s.set_session_label(title);
                    s.set_status(SurfaceState::Idle, "Ready", "");
                }
            });
        });
    }

    // Wire Custom instructions, Cursor speed, and Reset memory Settings callbacks.
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_save_custom_instructions(move |text| {
            let mut p = pr.lock().unwrap();
            p.custom_instructions = text.to_string();
            let _ = p.save_to(&pp);
            if let Some(u) = ui_w.upgrade() {
                u.set_key_feedback("Custom instructions saved.".into());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_cycle_cursor_speed(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                p.cursor_speed = p.cursor_speed.next();
                let _ = p.save_to(&pp);
                p.cursor_speed
            };
            crate::overlay::hud_snapshot::set_cursor_glide_ms(next.glide_ms());
            if let Some(u) = ui_w.upgrade() {
                u.set_cursor_speed_label(next.label().into());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_cursor_motion_trails(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                p.cursor_motion_trails = !p.cursor_motion_trails;
                let _ = p.save_to(&pp);
                p.cursor_motion_trails
            };
            crate::overlay::hud_snapshot::set_cursor_motion_trails(next);
            if let Some(u) = ui_w.upgrade() {
                u.set_cursor_motion_trails(next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let conf_w = confirm.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ac_timer = active_confirm.clone();
        ui.on_toggle_action_timer(move || {
            if ac_timer.lock().unwrap().as_ref().is_some_and(|pending| {
                matches!(
                    pending.ask_action,
                    crate::control::AskAction::WaitTwoSeconds(_)
                )
            }) {
                return;
            }
            let next = {
                let mut p = pr.lock().unwrap();
                p.action_timer_enabled = !p.action_timer_enabled;
                let _ = p.save_to(&pp);
                p.action_timer_enabled
            };
            if let Some(c) = conf_w.upgrade() {
                c.set_action_timer_enabled(next);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_action_timer_enabled(next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let mem = memory_vm.clone();
        let journal = session_journal.clone();
        let mp = memory_path.clone();
        let dd = data_dir.clone();
        ui.on_confirm_reset_memory_action(move || {
            let _ = std::fs::write(&mp, "[]");
            journal.lock().unwrap().clear();
            let mut m = MemoryViewModel::load_from_file(&mp);
            m.load_markdown_notes(&dd.join("memory"));
            let rows = m.visible_rows();
            *mem.borrow_mut() = m;
            if let Some(u) = ui_w.upgrade() {
                u.set_memory_rows(ModelRc::new(VecModel::from(rows)));
                u.set_key_feedback("Saved UI memory cleared.".into());
            }
        });
    }

    // --- Benson Schedule & Preferences live callbacks ---
    {
        let ui_w = ui.as_weak();
        let sched = scheduler.clone();
        let sp = schedule_path.clone();
        ui.on_add_schedule(move |text, time, is_reminder| {
            let draft = crate::ui::schedule::ScheduleDraft {
                text: text.to_string(),
                time: time.to_string(),
                is_reminder,
                often: crate::ui::schedule::ScheduleOften::Daily,
                ..Default::default()
            };
            let res = sched.borrow_mut().save_draft(&draft);
            match res {
                Ok(_) => {
                    let _ = sched.borrow().save_to(&sp);
                    let rows = sched
                        .borrow()
                        .items()
                        .iter()
                        .map(|item| ScheduleRow {
                            id: item.id.as_str().into(),
                            label: item.label.as_str().into(),
                            detail: item.detail().into(),
                            paused: item.is_paused,
                        })
                        .collect::<Vec<_>>();
                    if let Some(u) = ui_w.upgrade() {
                        u.set_schedule_rows(ModelRc::new(VecModel::from(rows)));
                        u.set_schedule_text_draft("".into());
                        u.set_schedule_feedback("Schedule saved.".into());
                    }
                }
                Err(prob) => {
                    if let Some(u) = ui_w.upgrade() {
                        u.set_schedule_feedback(prob.message().into());
                    }
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let sched = scheduler.clone();
        let sp = schedule_path.clone();
        ui.on_toggle_schedule_paused(move |id| {
            let id_s = id.to_string();
            let cur = sched
                .borrow()
                .items()
                .iter()
                .find(|i| i.id == id_s)
                .map(|i| i.is_paused);
            if let Some(paused) = cur {
                sched.borrow_mut().set_paused(&id_s, !paused);
                let _ = sched.borrow().save_to(&sp);
                let rows = sched
                    .borrow()
                    .items()
                    .iter()
                    .map(|item| ScheduleRow {
                        id: item.id.as_str().into(),
                        label: item.label.as_str().into(),
                        detail: item.detail().into(),
                        paused: item.is_paused,
                    })
                    .collect::<Vec<_>>();
                if let Some(u) = ui_w.upgrade() {
                    u.set_schedule_rows(ModelRc::new(VecModel::from(rows)));
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let sched = scheduler.clone();
        let sp = schedule_path;
        ui.on_delete_schedule(move |id| {
            let id_s = id.to_string();
            if sched.borrow_mut().delete(&id_s) {
                let _ = sched.borrow().save_to(&sp);
                let rows = sched
                    .borrow()
                    .items()
                    .iter()
                    .map(|item| ScheduleRow {
                        id: item.id.as_str().into(),
                        label: item.label.as_str().into(),
                        detail: item.detail().into(),
                        paused: item.is_paused,
                    })
                    .collect::<Vec<_>>();
                if let Some(u) = ui_w.upgrade() {
                    u.set_schedule_rows(ModelRc::new(VecModel::from(rows)));
                    u.set_schedule_feedback("Schedule deleted.".into());
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_launch_at_login(move || {
            let target = !pr.lock().unwrap().launch_at_login;
            match crate::ui::launch_at_login::set_enabled(target) {
                Ok(()) => {
                    let mut p = pr.lock().unwrap();
                    p.launch_at_login = target;
                    let _ = p.save_to(&pp);
                    if let Some(u) = ui_w.upgrade() {
                        u.set_launch_at_login(target);
                    }
                }
                Err(msg) => {
                    if let Some(u) = ui_w.upgrade() {
                        u.set_launch_at_login(!target);
                        u.set_key_feedback(msg.into());
                    }
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_updates_automatically(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                let v = !p.updates_automatically.unwrap_or(false);
                p.updates_automatically = Some(v);
                let _ = p.save_to(&pp);
                v
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_updates_automatically(next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_chimes_enabled(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                p.chimes_enabled = !p.chimes_enabled;
                let _ = p.save_to(&pp);
                p.chimes_enabled
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_chimes_enabled(next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_stealth_exclude_capture(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                p.stealth_exclude_capture = !p.stealth_exclude_capture;
                let _ = p.save_to(&pp);
                p.stealth_exclude_capture
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_stealth_exclude_capture(next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let sp = sessions_path.clone();
        ui.on_toggle_remembers_conversation(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                p.remembers_conversation = !p.remembers_conversation;
                if let Err(e) = p.save_to(&pp) {
                    tracing::warn!(error = %e, "failed to save ui_state.json");
                }
                p.remembers_conversation
            };
            if !next && let Err(e) = SessionStore::purge_persisted_file(&sp) {
                tracing::warn!(error = %e, path = %sp.display(), "failed to purge sessions.json");
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_remembers_conversation(next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_save_call_me_name(move |name| {
            let cleaned = name.trim().to_owned();
            {
                let mut p = pr.lock().unwrap();
                p.call_me_name = cleaned.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_call_me_name(cleaned.into());
                u.set_key_feedback("Saved preferred name.".into());
            }
        });
    }

    // Enable Full mode — strictly gated by real physical-input attestation!
    let ui_w = ui.as_weak();
    #[cfg(windows)]
    let surf_full = surface.clone();
    let tray_full = tray.clone();
    let pr_full = prefs.clone();
    let pp_full = prefs_path.clone();
    let h_full = host.clone();
    let rt_full = runtime_handle.clone();
    let ss_full = session_store.clone();
    let route_full = current_route_label.clone();
    ui.on_confirm_enable_full(move || {
        let physical_ok = is_hook_active() && is_recent_physical_input(PHYSICAL_INPUT_WINDOW_MS);
        if !physical_ok {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_key_feedback(
                    "Blocked: Enable Full requires a real physical click or keypress. Injected or UI Automation input is refused."
                        .into(),
                );
            }
            return;
        }
        match authorize_full_mode_from_ui(true, true) {
            Ok(token) => match store_full_mode_consent(&token) {
                Ok(()) => {
                    set_full_mode_indicator(true);
                    {
                        let mut p = pr_full.lock().unwrap();
                        p.execution_style = "drive".into();
                        let _ = p.save_to(&pp_full);
                    }
                    let h = h_full.clone();
                    rt_full.spawn(async move {
                        let _ = h.set_permission_mode_full(token).await;
                        let _ = h.set_execution_mode(crate::control::ExecutionMode::Standard).await;
                    });
                    let _ = tray_full.update(build_quick_panel(
                        route_full.lock().unwrap().clone(),
                        None,
                        &ss_full.lock().unwrap(),
                    ));
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_full_mode_active(true);
                        ui.set_execution_style("drive".into());
                        ui.set_key_feedback(
                            "Full mode enabled. Press Alt+S or Esc to stop at any time.".into(),
                        );
                    }
                    #[cfg(windows)]
                    if let Some(ref s) = surf_full {
                        s.set_full(true);
                    }
                }
                Err(e) => {
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_key_feedback(format!("Could not enable Full mode: {e}").into());
                    }
                }
            },
            Err(e) => {
                if let Some(ui) = ui_w.upgrade() {
                    ui.set_key_feedback(format!("Could not enable Full mode: {e}").into());
                }
            }
        }
    });

    // Shared SIWC cancellation handle (reuses `siwc_auth` created above)
    let siwc_cancel = SiwcCancelState::default();

    // Auto-launch SetupWizardWindow on first run, and allow re-opening from Settings.
    let setup_slot: Rc<RefCell<Option<SetupWizardWindow>>> = Rc::new(RefCell::new(None));
    let should_run_setup = {
        let p = prefs.lock().unwrap();
        !p.setup_completed && !p.setup_skipped
    };
    if should_run_setup
        && let Ok(sw) = spawn_setup_wizard(
            initial_dark,
            toml_text.clone(),
            prefs.clone(),
            prefs_path.clone(),
            ui.as_weak(),
            active_provider_id.clone(),
            has_provider_ready.clone(),
            siwc_auth.clone(),
            siwc_cancel.clone(),
            #[cfg(windows)]
            surface.clone(),
        )
    {
        *setup_slot.borrow_mut() = Some(sw);
    }
    {
        let slot = setup_slot.clone();
        let tc = toml_text.clone();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        let ap = active_provider_id.clone();
        let hpr = has_provider_ready.clone();
        let sa = siwc_auth.clone();
        let sc = siwc_cancel.clone();
        #[cfg(windows)]
        let surf_sw = surface.clone();
        ui.on_open_setup_wizard(move || {
            let dark = ui_w.upgrade().is_some_and(|u| u.get_dark_mode());
            if let Ok(sw) = spawn_setup_wizard(
                dark,
                tc.clone(),
                pr.clone(),
                pp.clone(),
                ui_w.clone(),
                ap.clone(),
                hpr.clone(),
                sa.clone(),
                sc.clone(),
                #[cfg(windows)]
                surf_sw.clone(),
            ) {
                *slot.borrow_mut() = Some(sw);
            }
        });
    }

    // --- Freefall-inspired Main Menu callbacks ---
    let copy_text_to_clipboard = |text: String| -> bool {
        #[cfg(windows)]
        {
            use std::io::Write;
            use std::os::windows::process::CommandExt;
            use std::process::{Command, Stdio};
            // Local non-desktop UI helper: copy text to system clipboard (no secrets in argv/logs).
            let Ok(mut child) = Command::new("clip.exe")
                .creation_flags(0x0800_0000)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                return false;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            child.wait().is_ok_and(|s| s.success())
        }
        #[cfg(not(windows))]
        {
            let _ = text;
            false
        }
    };

    // Ask / Stop / Live / Replay
    {
        let disp = dispatch_cmd.clone();
        ui.on_submit_ask(move |text| {
            let t = text.trim().to_string();
            if !t.is_empty() {
                let (hwnd, title) = capture_external_foreground();
                disp(t, hwnd, title, false, false);
            }
        });
    }
    {
        let tstop = trigger_stop.clone();
        ui.on_stop_task(move || {
            tstop();
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        let h_s = host.clone();
        let rt_s = runtime_handle.clone();
        ui.on_set_execution_style(move |style| {
            let s = style.to_string();
            let full_auth = load_authorized_mode() == PermissionMode::Full;
            let allowed = if s == "drive" { full_auth } else { true };
            if !allowed {
                if let Some(u) = ui_w.upgrade() {
                    u.set_active_tab(MainTab::Safety);
                }
                return;
            }
            {
                let mut p = pr.lock().unwrap();
                p.execution_style = s.clone();
                let _ = p.save_to(&pp);
            }
            let mode = execution_mode_for_style(&s);
            let h = h_s.clone();
            rt_s.spawn(async move {
                let _ = h.set_execution_mode(mode).await;
            });
            if let Some(u) = ui_w.upgrade() {
                u.set_execution_style(s.into());
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_toggle_background_mode(move |on| {
            {
                let mut p = pr.lock().unwrap();
                p.background_mode = on;
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_background_mode(on);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_copy_answer(move || {
            if let Some(u) = ui_w.upgrade() {
                let text = u.get_answer_text().to_string();
                let ok = copy_text_to_clipboard(text);
                u.set_diagnostic_feedback(
                    if ok {
                        "Copied answer."
                    } else {
                        "Could not copy."
                    }
                    .into(),
                );
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_insert_answer(move || {
            if let Some(u) = ui_w.upgrade() {
                let text = u.get_answer_text().to_string();
                let ok = copy_text_to_clipboard(text);
                u.set_diagnostic_feedback(
                    if ok {
                        "Copied answer to clipboard — paste where needed (safe insert)."
                    } else {
                        "Could not copy answer."
                    }
                    .into(),
                );
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_dismiss_answer(move || {
            if let Some(u) = ui_w.upgrade() {
                u.set_answer_text("".into());
                u.set_answer_is_error(false);
            }
        });
    }
    {
        let disp = dispatch_cmd.clone();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_replay_task(move |req| {
            let text = req.trim().to_string();
            if text.is_empty() {
                return;
            }
            {
                let mut p = pr.lock().unwrap();
                p.execution_style = "dry-run".into();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_execution_style("dry-run".into());
                u.set_active_tab(MainTab::Home);
            }
            let (hwnd, title) = capture_external_foreground();
            disp(text, hwnd, title, false, false);
        });
    }

    // History search, copy log, CSV export
    {
        let aa = all_activity.clone();
        let af = current_activity_filter.clone();
        let ui_w = ui.as_weak();
        ui.on_history_search_changed(move |q| {
            let query = q.trim().to_ascii_lowercase();
            let f = af.lock().unwrap().clone();
            let rows: Vec<_> = filter_activity_rows(&aa.lock().unwrap(), &f)
                .into_iter()
                .filter(|r| {
                    query.is_empty()
                        || r.request.to_ascii_lowercase().contains(&query)
                        || r.outcome.to_ascii_lowercase().contains(&query)
                })
                .collect();
            if let Some(u) = ui_w.upgrade() {
                u.set_activity_rows(ModelRc::new(VecModel::from(rows)));
            }
        });
    }
    {
        let aa = all_activity.clone();
        let ui_w = ui.as_weak();
        ui.on_copy_history_log(move || {
            let text = aa
                .lock()
                .unwrap()
                .iter()
                .map(|r| {
                    format!(
                        "{}\t{}\t{}\t{} ms",
                        r.time, r.request, r.outcome, r.latency_ms
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let ok = copy_text_to_clipboard(text);
            if let Some(u) = ui_w.upgrade() {
                u.set_diagnostic_feedback(
                    if ok {
                        "Copied history log."
                    } else {
                        "Could not copy log."
                    }
                    .into(),
                );
            }
        });
    }
    {
        let aa = all_activity.clone();
        let dd = data_dir.clone();
        let ui_w = ui.as_weak();
        ui.on_clear_history_log(move || {
            aa.lock().unwrap().clear();
            let telem_dir = dd.join("telemetry");
            if let Ok(entries) = std::fs::read_dir(&telem_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with("action_log-") && name.ends_with(".jsonl") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_activity_rows(ModelRc::new(VecModel::from(
                    Vec::<crate::ui::ActivityRow>::new(),
                )));
                u.set_skipped_log_lines(0);
                u.set_diagnostic_feedback("History cleared.".into());
            }
        });
    }
    {
        let aa = all_activity.clone();
        let dd = data_dir.clone();
        let ui_w = ui.as_weak();
        ui.on_export_activity_csv(move || {
            let path = dd.join("history_export.csv");
            let mut csv = String::from("time,source,request,outcome,latency_ms,model_calls\n");
            for r in aa.lock().unwrap().iter() {
                csv.push_str(&format!(
                    "\"{}\",\"{}\",\"{}\",\"{}\",{},{}\n",
                    r.time,
                    r.source,
                    r.request.replace('"', "\"\""),
                    r.outcome.replace('"', "\"\""),
                    r.latency_ms,
                    r.model_calls
                ));
            }
            let msg = match std::fs::write(&path, csv) {
                Ok(()) => format!("Exported history to {}", path.display()),
                Err(e) => format!("Export failed: {e}"),
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_diagnostic_feedback(msg.into());
            }
        });
    }

    // Diagnostic report (never includes keys, transcripts, or screenshots!)
    {
        let pr = prefs.clone();
        let ui_w = ui.as_weak();
        ui.on_copy_diagnostic_report(move || {
            let report = {
                let p = pr.lock().unwrap();
                format!(
                    "Aries Diagnostic Report\nVersion: {}\nPrimary provider: {}\nCustom endpoint set: {}\nHelper/Decision: {} ({})\nExecution style: {}\nVoice local: {}\nLocal STT model: {}\nHide password managers: {}\nStealth capture exclude: {}\nConfirm risky: {} ({} s)\n",
                    env!("CARGO_PKG_VERSION"),
                    p.active_provider.as_deref().unwrap_or("none"),
                    !p.custom_endpoint.trim().is_empty(),
                    p.decider_provider,
                    p.decider_model,
                    p.execution_style,
                    p.voice_stays_local,
                    if p.local_stt_model.is_empty() { "default-local" } else { &p.local_stt_model },
                    p.hide_password_managers,
                    p.stealth_exclude_capture,
                    p.confirm_risky,
                    p.confirm_countdown_secs,
                )
            };
            let ok = copy_text_to_clipboard(report);
            if let Some(u) = ui_w.upgrade() {
                u.set_diagnostic_feedback(
                    if ok {
                        "Copied diagnostic report (no keys or screenshots included)."
                    } else {
                        "Could not copy diagnostic report."
                    }
                    .into(),
                );
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_check_updates(move || {
            let w = ui_w.clone();
            thread::spawn(move || {
                let msg = format!(
                    "Running Aries v{} (local build). Automatic release downloads are opt-in.",
                    env!("CARGO_PKG_VERSION")
                );
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_diagnostic_feedback(msg.into());
                    }
                });
            });
        });
    }
    {
        let dd = data_dir.clone();
        ui.on_open_data_folder(move || {
            #[cfg(windows)]
            {
                // Local non-desktop UI helper: open local data directory in Explorer (no secrets).
                let _ = std::process::Command::new("explorer.exe").arg(&dd).spawn();
            }
        });
    }
    {
        let sf = stop_flag.clone();
        let tray_q = tray.clone();
        #[cfg(windows)]
        let surf_q = surface.clone();
        ui.on_quit_app(move || {
            sf.store(true, Ordering::Relaxed);
            #[cfg(windows)]
            if let Some(ref s) = surf_q {
                s.quit();
            }
            tray_q.shutdown();
            let _ = slint::quit_event_loop();
        });
    }

    // Helper / Decision model selection & custom config
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let toml_d = toml_text.clone();
        let ui_w = ui.as_weak();
        ui.on_select_decider(move |id| {
            let id_s = id.to_string();
            let list = crate::ui::main_vm::load_decider_providers_from_toml(&toml_d, &id_s);
            let picked = list.iter().find(|d| d.id == id_s.as_str()).cloned();
            let (name, def_model, def_url) = picked
                .map(|d| {
                    (
                        d.name.to_string(),
                        d.default_model.to_string(),
                        d.base_url.to_string(),
                    )
                })
                .unwrap_or_else(|| (id_s.clone(), String::new(), String::new()));
            {
                let mut p = pr.lock().unwrap();
                p.decider_provider = id_s.clone();
                if !def_model.is_empty() {
                    p.decider_model = def_model.clone();
                }
                if id_s != "custom" {
                    p.decider_endpoint = def_url.clone();
                }
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_decider_provider_id(id_s.into());
                u.set_decider_provider_name(name.clone().into());
                if !def_model.is_empty() {
                    u.set_decider_model(def_model.into());
                }
                u.set_decider_endpoint(def_url.into());
                u.set_decider_providers(ModelRc::new(VecModel::from(list)));
                u.set_decider_feedback(format!("Helper decision model set to {name}.").into());
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_save_decider_config(move |id, model, endpoint| {
            let id_s = id.to_string();
            let m = model.trim().to_string();
            let ep = endpoint.trim().to_string();
            {
                let mut p = pr.lock().unwrap();
                p.decider_provider = id_s;
                p.decider_model = m.clone();
                p.decider_endpoint = ep.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_decider_feedback(
                    format!("Saved decision route: model='{m}' endpoint='{ep}'.").into(),
                );
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_save_custom_endpoint(move |endpoint, model| {
            let ep = endpoint.trim().to_string();
            let m = model.trim().to_string();
            if !ep.is_empty() && !(ep.starts_with("http://") || ep.starts_with("https://")) {
                if let Some(u) = ui_w.upgrade() {
                    u.set_custom_endpoint_feedback(
                        "Endpoint URL must start with http:// or https://".into(),
                    );
                }
                return;
            }
            {
                let mut p = pr.lock().unwrap();
                p.custom_endpoint = ep.clone();
                p.custom_model = m.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_custom_endpoint_feedback(
                    if ep.is_empty() {
                        "Cleared custom endpoint."
                    } else {
                        "Saved custom endpoint."
                    }
                    .into(),
                );
            }
        });
    }

    // CodexOAuth / Codex CLI startup state (never blocks UI thread, never forces ChatGPT selected!)
    {
        let active_chatgpt_model = model_mic_router
            .lock()
            .unwrap()
            .active_selection()
            .filter(|(p, _)| *p == "chatgpt")
            .map(|(_, m)| m.to_string())
            .unwrap_or_default();
        ui.set_siwc_selected_model(active_chatgpt_model.into());
        let cx_stat = codex_status_cache.clone();
        let cx_models = siwc_models_cache.clone();
        let toml_cx = toml_text.clone();
        let router_cx = model_mic_router.clone();
        let hpr_cx = has_provider_ready.clone();
        let rt_cx = runtime_handle.clone();
        let ui_w = ui.as_weak();
        thread::spawn(move || {
            let siwc_auth = Arc::new(crate::models::siwc_auth::SiwcAuthManager::production());
            let summary = siwc_auth.account_summary();
            let codex_signed_in = summary.connected;
            let label = if summary.email.trim().is_empty() {
                "ChatGPT".to_string()
            } else {
                summary.email.clone()
            };
            let status_text = if codex_signed_in {
                "Signed in with ChatGPT Plus/Pro (SIWC).".to_string()
            } else {
                "Not signed in (Paid ChatGPT Plus/Pro plan required)".to_string()
            };
            *cx_stat.lock().unwrap() = (codex_signed_in, status_text.clone());
            let w_init = ui_w.clone();
            let toml_i = toml_cx.clone();
            let router_i = router_cx.clone();
            let cx_models_i = cx_models.clone();
            let hpr_i = hpr_cx.clone();
            let status_i = status_text.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let sel = router_i
                    .lock()
                    .unwrap()
                    .active_selection()
                    .map(|(p, m)| (p.to_string(), m.to_string()));
                let live_models = cx_models_i.lock().unwrap().clone();
                let rows = build_provider_rows_unified(
                    &toml_i,
                    sel.as_ref().map(|(p, _)| p.as_str()),
                    sel.as_ref().map(|(_, m)| m.as_str()),
                    codex_signed_in,
                    &status_i,
                    &live_models,
                );
                let ready = rows
                    .iter()
                    .any(|p| p.key_configured || p.is_local || p.auth_ready);
                hpr_i.store(ready, Ordering::Release);
                if let Some(u) = w_init.upgrade() {
                    u.set_siwc_connected(codex_signed_in);
                    u.set_siwc_account_label(label.into());
                    u.set_siwc_is_error(false);
                    if codex_signed_in {
                        u.set_siwc_status_text(status_i.into());
                    }
                    u.set_providers(ModelRc::new(VecModel::from(rows)));
                    u.set_needs_setup(!ready);
                }
            });
            if codex_signed_in {
                let w = ui_w;
                let cx_stat_m = cx_stat;
                rt_cx.spawn(async move {
                    let client =
                        crate::models::brain::siwc_responses::SiwcResponsesClient::production(
                            siwc_auth,
                        );
                    let res = client.list_models().await;
                    if let Ok(ref models) = res {
                        *cx_models.lock().unwrap() = models
                            .iter()
                            .map(|m| (m.slug.clone(), m.display_name.clone()))
                            .collect();
                    }
                    let _ = slint::invoke_from_event_loop(move || {
                        let sel = router_cx
                            .lock()
                            .unwrap()
                            .active_selection()
                            .map(|(p, m)| (p.to_string(), m.to_string()));
                        let (signed_in, stat_txt) = cx_stat_m.lock().unwrap().clone();
                        let live_models = cx_models.lock().unwrap().clone();
                        let prov_rows = build_provider_rows_unified(
                            &toml_cx,
                            sel.as_ref().map(|(p, _)| p.as_str()),
                            sel.as_ref().map(|(_, m)| m.as_str()),
                            signed_in,
                            &stat_txt,
                            &live_models,
                        );
                        let ready = prov_rows
                            .iter()
                            .any(|p| p.key_configured || p.is_local || p.auth_ready);
                        hpr_cx.store(ready, Ordering::Release);
                        if let Some(u) = w.upgrade() {
                            match res {
                                Ok(models) => {
                                    u.set_siwc_is_error(false);
                                    let rows: Vec<crate::ui::SiwcModelRow> = models
                                        .into_iter()
                                        .map(|m| crate::ui::SiwcModelRow {
                                            slug: m.slug.into(),
                                            display_name: m.display_name.into(),
                                        })
                                        .collect();
                                    if rows.is_empty() {
                                        u.set_siwc_status_text(
                                            "Connected, but SIWC returned 0 models. Click Refresh models."
                                                .into(),
                                        );
                                    }
                                    u.set_siwc_models(ModelRc::new(VecModel::from(rows)));
                                }
                                Err(e) => {
                                    u.set_siwc_is_error(true);
                                    u.set_siwc_status_text(
                                        format!("Signed in, but could not load models: {e}").into(),
                                    );
                                }
                            }
                            u.set_providers(ModelRc::new(VecModel::from(prov_rows)));
                            u.set_needs_setup(!ready);
                        }
                    });
                });
            }
        });
    }
    {
        let cancel_in = siwc_cancel.clone();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ap = active_provider_id.clone();
        let ui_w = ui.as_weak();
        #[cfg(windows)]
        let surf_siwc_in = surface.clone();
        ui.on_siwc_sign_in(move || {
            spawn_codex_cli_sign_in(
                cancel_in.clone(),
                pr.clone(),
                pp.clone(),
                ap.clone(),
                None,
                ui_w.clone(),
                #[cfg(windows)]
                surf_siwc_in.clone(),
            );
        });
    }
    {
        let cancel_c = siwc_cancel.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_cancel_sign_in(move || {
            cancel_c.cancel();
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_busy(false);
                u.set_siwc_is_error(false);
                u.set_siwc_status_text("Sign-in cancelled.".into());
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_siwc_dismiss_error(move || {
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_is_error(false);
                if u.get_siwc_connected() {
                    u.set_siwc_status_text("Signed in with CodexOAuth.".into());
                } else {
                    u.set_siwc_status_text(
                        "Not signed in. Uses your CodexOAuth login without an API key.".into(),
                    );
                }
            }
        });
    }
    {
        let auth_rst = siwc_auth.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_reset_registration(move || {
            let msg = match auth_rst.clear_pending_registration() {
                Ok(true) => "Saved pending registration cleared. Next sign-in will register a new app (pick the account you want in the browser).",
                Ok(false) => "No pending registration was saved. Ready for a fresh sign-in.",
                Err(_) => "Could not clear pending registration.",
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_is_error(false);
                u.set_siwc_status_text(msg.into());
            }
        });
    }
    {
        let router_so = model_mic_router.clone();
        let apply_so = apply_model_selection.clone();
        let toml_so = toml_text.clone();
        let cx_stat_so = codex_status_cache.clone();
        let cx_models_so = siwc_models_cache.clone();
        let hpr_so = has_provider_ready.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_sign_out(move || {
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_busy(true);
            }
            let was_chatgpt = router_so
                .lock()
                .unwrap()
                .active_selection()
                .is_some_and(|(p, _)| p == "chatgpt");
            *cx_stat_so.lock().unwrap() = (false, "Not signed in".to_string());
            cx_models_so.lock().unwrap().clear();
            if was_chatgpt {
                apply_so(
                    None,
                    Some("Signed out of CodexOAuth; active model cleared.".into()),
                );
            }
            let toml_bg = toml_so.clone();
            let router_bg = router_so.clone();
            let cx_stat_bg = cx_stat_so.clone();
            let cx_models_bg = cx_models_so.clone();
            let hpr_bg = hpr_so.clone();
            thread::spawn(move || {
                let res = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| crate::models::siwc_auth::SiwcError::Callback(e.to_string()))
                    .and_then(|rt| {
                        rt.block_on(
                            crate::models::siwc_auth::SiwcAuthManager::production().sign_out(),
                        )
                    });
                let _ = slint::invoke_from_event_loop(move || {
                    let sel = router_bg
                        .lock()
                        .unwrap()
                        .active_selection()
                        .map(|(p, m)| (p.to_string(), m.to_string()));
                    let (signed_in, stat_txt) = cx_stat_bg.lock().unwrap().clone();
                    let live_models = cx_models_bg.lock().unwrap().clone();
                    let prov_rows = build_provider_rows_unified(
                        &toml_bg,
                        sel.as_ref().map(|(p, _)| p.as_str()),
                        sel.as_ref().map(|(_, m)| m.as_str()),
                        signed_in,
                        &stat_txt,
                        &live_models,
                    );
                    let ready = prov_rows
                        .iter()
                        .any(|p| p.key_configured || p.is_local || p.auth_ready);
                    hpr_bg.store(ready, Ordering::Release);
                    if let Some(u) = w.upgrade() {
                        u.set_siwc_busy(false);
                        u.set_siwc_connected(false);
                        u.set_siwc_is_error(false);
                        u.set_use_chatgpt_plan(false);
                        u.set_codex_usable(false);
                        u.set_siwc_selected_model("".into());
                        u.set_siwc_models(ModelRc::new(VecModel::from(Vec::<
                            crate::ui::SiwcModelRow,
                        >::new(
                        ))));
                        u.set_providers(ModelRc::new(VecModel::from(prov_rows)));
                        u.set_needs_setup(!ready);
                        match res {
                            Ok(_) => u.set_siwc_status_text("Signed out of ChatGPT SIWC.".into()),
                            Err(e) => u.set_siwc_status_text(e.to_string().into()),
                        }
                    }
                });
            });
        });
    }
    {
        let rt_ref = runtime_handle.clone();
        let toml_ref = toml_text.clone();
        let router_ref = model_mic_router.clone();
        let cx_stat_ref = codex_status_cache.clone();
        let cx_models_ref = siwc_models_cache.clone();
        let hpr_ref = has_provider_ready.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_refresh_models(move || {
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_busy(true);
                u.set_siwc_is_error(false);
            }
            let toml_m = toml_ref.clone();
            let router_m = router_ref.clone();
            let cx_s = cx_stat_ref.clone();
            let cx_m = cx_models_ref.clone();
            let hpr_m = hpr_ref.clone();
            rt_ref.spawn(async move {
                let auth = Arc::new(crate::models::siwc_auth::SiwcAuthManager::production());
                let client =
                    crate::models::brain::siwc_responses::SiwcResponsesClient::production(auth);
                let res = client.list_models().await;
                if let Ok(ref models) = res {
                    *cx_m.lock().unwrap() = models
                        .iter()
                        .map(|m| (m.slug.clone(), m.display_name.clone()))
                        .collect();
                }
                let _ = slint::invoke_from_event_loop(move || {
                    let sel = router_m
                        .lock()
                        .unwrap()
                        .active_selection()
                        .map(|(p, m)| (p.to_string(), m.to_string()));
                    let (signed_in, stat_txt) = cx_s.lock().unwrap().clone();
                    let live_models = cx_m.lock().unwrap().clone();
                    let prov_rows = build_provider_rows_unified(
                        &toml_m,
                        sel.as_ref().map(|(p, _)| p.as_str()),
                        sel.as_ref().map(|(_, m)| m.as_str()),
                        signed_in,
                        &stat_txt,
                        &live_models,
                    );
                    let ready = prov_rows
                        .iter()
                        .any(|p| p.key_configured || p.is_local || p.auth_ready);
                    hpr_m.store(ready, Ordering::Release);
                    if let Some(u) = w.upgrade() {
                        u.set_siwc_busy(false);
                        match res {
                            Ok(models) => {
                                let rows: Vec<crate::ui::SiwcModelRow> = models
                                    .into_iter()
                                    .map(|m| crate::ui::SiwcModelRow {
                                        slug: m.slug.into(),
                                        display_name: m.display_name.into(),
                                    })
                                    .collect();
                                u.set_siwc_is_error(rows.is_empty());
                                u.set_siwc_status_text(
                                    if rows.is_empty() {
                                        "SIWC returned 0 models for this account.".into()
                                    } else {
                                        format!("Loaded {} models from ChatGPT SIWC.", rows.len())
                                    }
                                    .into(),
                                );
                                u.set_siwc_models(ModelRc::new(VecModel::from(rows)));
                            }
                            Err(e) => {
                                u.set_siwc_is_error(true);
                                u.set_siwc_status_text(e.to_string().into());
                            }
                        }
                        u.set_providers(ModelRc::new(VecModel::from(prov_rows)));
                        u.set_needs_setup(!ready);
                    }
                });
            });
        });
    }
    {
        let router_siwc = model_mic_router.clone();
        let apply_siwc = apply_model_selection.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_select_model(move |slug| {
            let s = slug.trim().to_string();
            if s.is_empty() {
                return;
            }
            let already = router_siwc
                .lock()
                .unwrap()
                .active_selection()
                .is_some_and(|(p, m)| p == "chatgpt" && m == s);
            if already {
                apply_siwc(None, None);
            } else {
                apply_siwc(Some(("chatgpt".into(), s.clone())), None);
                if let Some(u) = ui_w.upgrade() {
                    u.set_siwc_is_error(false);
                    u.set_siwc_status_text(format!("Active model set to {s}.").into());
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_siwc_open_usage(move || {
            if let Err(e) =
                open_url_in_default_browser(crate::models::siwc_auth::USAGE_SETTINGS_URL)
                && let Some(u) = ui_w.upgrade()
            {
                u.set_siwc_status_text(format!("Could not open usage page ({e}).").into());
            }
        });
    }

    // ChatGPT Plus/Pro (official SIWC) status check
    {
        let ui_w = ui.as_weak();
        ui.on_check_codex_plan(move || {
            let w = ui_w.clone();
            thread::spawn(move || {
                let summary =
                    crate::models::siwc_auth::SiwcAuthManager::production().account_summary();
                let txt = if summary.connected {
                    "Signed in with ChatGPT Plus/Pro (SIWC)."
                } else {
                    "Not signed in. Paid ChatGPT Plus/Pro plan required."
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_codex_usable(summary.connected);
                        u.set_codex_can_sign_in(!summary.connected);
                        u.set_codex_status_text(txt.into());
                    }
                });
            });
        });
    }
    {
        let cancel_cx = siwc_cancel.clone();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ap = active_provider_id.clone();
        let ui_w = ui.as_weak();
        #[cfg(windows)]
        let surf_cx = surface.clone();
        ui.on_sign_in_codex(move || {
            spawn_codex_cli_sign_in(
                cancel_cx.clone(),
                pr.clone(),
                pp.clone(),
                ap.clone(),
                None,
                ui_w.clone(),
                #[cfg(windows)]
                surf_cx.clone(),
            );
        });
    }
    {
        let router_cx = model_mic_router.clone();
        let cx_stat_cx = codex_status_cache.clone();
        let cx_models_cx = siwc_models_cache.clone();
        let apply_cx = apply_model_selection.clone();
        let ui_w = ui.as_weak();
        ui.on_toggle_use_chatgpt_plan(move |on| {
            // Read cached Codex status instead of blocking the UI thread on Credential Manager.
            let codex_ready = ui_w
                .upgrade()
                .is_some_and(|u| u.get_codex_usable() || u.get_siwc_connected())
                || cx_stat_cx.lock().unwrap().0;
            if on && codex_ready {
                let slug = ui_w
                    .upgrade()
                    .map(|u| u.get_siwc_selected_model().to_string())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        cx_models_cx
                            .lock()
                            .unwrap()
                            .first()
                            .map(|(id, _)| id.clone())
                    })
                    .unwrap_or_else(|| DEFAULT_CHATGPT_MODEL.to_string());
                apply_cx(Some(("chatgpt_siwc".into(), slug)), None);
            } else if on {
                if let Some(u) = ui_w.upgrade() {
                    u.set_use_chatgpt_plan(false);
                    u.set_codex_status_text(
                        "Sign in with ChatGPT Plus/Pro (SIWC) above or pick a Free API key.".into(),
                    );
                }
            } else {
                let was_chatgpt = router_cx
                    .lock()
                    .unwrap()
                    .active_selection()
                    .is_some_and(|(p, _)| p == "chatgpt");
                if was_chatgpt {
                    apply_cx(None, None);
                } else if let Some(u) = ui_w.upgrade() {
                    u.set_use_chatgpt_plan(false);
                }
            }
        });
    }

    // General / Safety / Appearance toggles
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_set_high_contrast(move |v| {
            let mut p = pr.lock().unwrap();
            p.high_contrast = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_set_reduce_motion(move |v| {
            let mut p = pr.lock().unwrap();
            p.reduce_motion = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_show_buddy(move |v| {
            let mut p = pr.lock().unwrap();
            p.show_buddy = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_follow_cursor(move |v| {
            let mut p = pr.lock().unwrap();
            p.follow_cursor = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_drawing_on(move |v| {
            let mut p = pr.lock().unwrap();
            p.drawing_on = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_drawings_visible(move |v| {
            let mut p = pr.lock().unwrap();
            p.drawings_visible = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_speed_mode(move |mode| {
            let m = mode.to_string();
            {
                let mut p = pr.lock().unwrap();
                p.speed_mode = m.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_speed_mode(m.into());
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_confirm_risky(move |v| {
            let mut p = pr.lock().unwrap();
            p.confirm_risky = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        let ac_timer = active_confirm.clone();
        ui.on_set_confirm_countdown(move |secs| {
            if ac_timer.lock().unwrap().as_ref().is_some_and(|pending| {
                matches!(
                    pending.ask_action,
                    crate::control::AskAction::WaitTwoSeconds(_)
                )
            }) {
                return;
            }
            let clamped = secs.clamp(1, 10) as u8;
            {
                let mut p = pr.lock().unwrap();
                p.confirm_countdown_secs = clamped;
                p.action_timer_ms = u64::from(clamped) * 1000;
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_confirm_countdown_secs(clamped as i32);
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_pointer_tolerance(move |tol| {
            let t = tol.to_string();
            {
                let mut p = pr.lock().unwrap();
                p.pointer_tolerance = t.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_pointer_tolerance(t.into());
            }
        });
    }

    // Shortcuts
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_save_hotkeys(move |bar, extra_stop| {
            let b = bar.trim().to_string();
            let s = extra_stop.trim().to_string();
            {
                let mut p = pr.lock().unwrap();
                p.command_bar_hotkey = Some(b.clone());
                p.stop_extra_hotkey = s.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_shortcut_feedback(
                    "Hotkeys saved (restart Aries if global registration changes).".into(),
                );
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_reset_hotkeys(move || {
            {
                let mut p = pr.lock().unwrap();
                p.command_bar_hotkey = Some(DEFAULT_COMMAND_BAR_HOTKEY.into());
                p.stop_extra_hotkey.clear();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_bar_hotkey(DEFAULT_COMMAND_BAR_HOTKEY.into());
                u.set_stop_extra_hotkey("".into());
                u.set_shortcut_feedback("Restored default hotkeys.".into());
            }
        });
    }

    // Privacy & Per-app notes
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_capture_mode(move |mode, app_name| {
            let m = mode.to_string();
            let a = app_name.trim().to_string();
            {
                let mut p = pr.lock().unwrap();
                p.capture_mode = m.clone();
                p.private_app = a.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_capture_mode(m.into());
                u.set_private_app(a.into());
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_hide_password_managers(move |v| {
            let mut p = pr.lock().unwrap();
            p.hide_password_managers = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let notes = app_notes_store.clone();
        let np = app_notes_path.clone();
        let ui_w = ui.as_weak();
        ui.on_add_app_note(move |app, note| {
            let res = notes.borrow_mut().add_note(app.as_str(), note.as_str());
            if let Some(u) = ui_w.upgrade() {
                match res {
                    Ok(()) => {
                        let _ = notes.borrow().save(&np);
                        let rows: Vec<crate::ui::AppNoteRow> = notes
                            .borrow()
                            .apps
                            .iter()
                            .flat_map(|(a, list)| {
                                list.iter().map(move |n| crate::ui::AppNoteRow {
                                    app: a.as_str().into(),
                                    note: n.as_str().into(),
                                })
                            })
                            .collect();
                        u.set_app_notes(ModelRc::new(VecModel::from(rows)));
                        u.set_note_feedback("App note saved.".into());
                    }
                    Err(e) => u.set_note_feedback(e.into()),
                }
            }
        });
    }
    {
        let notes = app_notes_store.clone();
        let np = app_notes_path.clone();
        let ui_w = ui.as_weak();
        ui.on_remove_app_note(move |app| {
            notes.borrow_mut().remove_app(app.as_str());
            let _ = notes.borrow().save(&np);
            let rows: Vec<crate::ui::AppNoteRow> = notes
                .borrow()
                .apps
                .iter()
                .flat_map(|(a, list)| {
                    list.iter().map(move |n| crate::ui::AppNoteRow {
                        app: a.as_str().into(),
                        note: n.as_str().into(),
                    })
                })
                .collect();
            if let Some(u) = ui_w.upgrade() {
                u.set_app_notes(ModelRc::new(VecModel::from(rows)));
                u.set_note_feedback("Removed app note.".into());
            }
        });
    }

    // Voice & Local STT downloader (real streaming download + cancel + remove)
    let voice_rebind_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let rebind_voice_route = {
        let toml_v = toml_text.clone();
        let pr_v = prefs.clone();
        let dd_v = data_dir.clone();
        let router_v = model_mic_router.clone();
        let h_v = host.clone();
        let rt_v = runtime_handle.clone();
        let ui_v = ui.as_weak();
        let rebind_gen_v = voice_rebind_gen.clone();
        Arc::new(move || {
            let my_rebind_gen = rebind_gen_v.fetch_add(1, Ordering::AcqRel) + 1;
            let (sel, router_gen) = {
                let r = router_v.lock().unwrap();
                (
                    r.active_selection()
                        .map(|(p, m)| (p.to_string(), m.to_string())),
                    r.generation(),
                )
            };
            let Some((ap, am)) = sel else {
                return;
            };
            let (custom_ep, voice_local, stt_model) = {
                let p = pr_v.lock().unwrap();
                let ep = p.custom_endpoint.trim().to_string();
                (
                    (!ep.is_empty()).then_some(ep),
                    p.voice_stays_local,
                    p.local_stt_model.clone(),
                )
            };
            let toml_bg = toml_v.clone();
            let dd_bg = dd_v.clone();
            let h_bg = h_v.clone();
            let rt_bg = rt_v.clone();
            let router_bg = router_v.clone();
            let rebind_gen_bg = rebind_gen_v.clone();
            let w_bg = ui_v.clone();
            rt_bg.spawn(async move {
                let store = crate::config::LayeredCredentialsStore::new(
                    CredManStore::default(),
                    crate::config::EnvFileStore::new(dd_bg.join("env")),
                );
                let res = build_models_for_ui_selection_with_voice_checked(
                    &toml_bg,
                    Some(&ap),
                    Some(&am),
                    custom_ep.as_deref(),
                    UiVoiceRouteOptions {
                        voice_stays_local: voice_local,
                        local_stt_model: &stt_model,
                        local_stt_endpoint_override: None,
                    },
                    &store,
                )
                .await;
                if rebind_gen_bg.load(Ordering::Acquire) != my_rebind_gen
                    || !router_bg.lock().unwrap().is_current(router_gen)
                {
                    return;
                }
                match res {
                    Ok(build) => match h_bg.replace_models(build.bundle).await {
                        Err(err) => {
                            let msg = format!("Could not update voice route: {err}");
                            crate::models::speech::log_voice_debug("voice_rebind_error", &msg);
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(u) = w_bg.upgrade() {
                                    u.set_stt_feedback(msg.into());
                                }
                            });
                        }
                        Ok(()) => {
                            if let Some(notice) = build.speech_notice {
                                let notice_for_mic = notice.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(u) = w_bg.upgrade() {
                                        u.set_stt_feedback(notice.into());
                                        u.set_mic_error_message(notice_for_mic.into());
                                    }
                                });
                            }
                        }
                    },
                    Err(err) => {
                        let msg = format!("Voice route error: {err}");
                        crate::models::speech::log_voice_debug("voice_rebind_error", &msg);
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w_bg.upgrade() {
                                u.set_stt_feedback(msg.into());
                            }
                        });
                    }
                }
            });
        })
    };
    let stt_cancel = Arc::new(AtomicBool::new(false));
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let rebind = rebind_voice_route.clone();
        let ui_w = ui.as_weak();
        ui.on_set_voice_stays_local(move |on| {
            let active_stt = {
                let mut p = pr.lock().unwrap();
                p.voice_stays_local = on;
                if on {
                    p.live_mode = false;
                }
                let _ = p.save_to(&pp);
                if on {
                    p.local_stt_model.clone()
                } else {
                    String::new()
                }
            };
            rebind();
            if let Some(u) = ui_w.upgrade() {
                u.set_voice_stays_local(on);
                let msg = if on {
                    "Local STT enabled."
                } else {
                    "Local STT disconnected."
                };
                u.set_stt_feedback(msg.into());
                u.set_local_stt_models(ModelRc::new(VecModel::from(build_local_stt_rows(
                    &active_stt,
                    None,
                ))));
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let rebind = rebind_voice_route.clone();
        let ui_w = ui.as_weak();
        ui.on_disconnect_local_stt(move || {
            {
                let mut p = pr.lock().unwrap();
                p.voice_stays_local = false;
                let _ = p.save_to(&pp);
            }
            let active_stt = String::new();
            rebind();
            if let Some(u) = ui_w.upgrade() {
                u.set_voice_stays_local(false);
                u.set_stt_feedback("Local STT disconnected.".into());
                u.set_local_stt_models(ModelRc::new(VecModel::from(build_local_stt_rows(
                    &active_stt,
                    None,
                ))));
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_silence_duration(move |ms| {
            let v = ms.clamp(200, 2000) as u64;
            {
                let mut p = pr.lock().unwrap();
                p.silence_duration_ms = v;
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_silence_duration_ms(v as i32);
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_keep_listening(move |secs| {
            let v = secs.clamp(5, 120) as u64;
            {
                let mut p = pr.lock().unwrap();
                p.keep_listening_secs = v;
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_keep_listening_secs(v as i32);
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        const LANGS: &[&str] = &[
            "Auto", "en", "es", "fr", "de", "pt", "hi", "ar", "zh", "ja", "ko", "ru",
        ];
        ui.on_cycle_voice_language(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                let cur = if p.voice_language.is_empty() {
                    "Auto"
                } else {
                    p.voice_language.as_str()
                };
                let idx = LANGS.iter().position(|l| *l == cur).unwrap_or(0);
                let val = LANGS[(idx + 1) % LANGS.len()];
                p.voice_language = if val == "Auto" {
                    String::new()
                } else {
                    val.into()
                };
                let _ = p.save_to(&pp);
                val
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_voice_language(next.into());
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        ui.on_toggle_speak_replies(move |v| {
            let mut p = pr.lock().unwrap();
            p.speak_replies = v;
            let _ = p.save_to(&pp);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_tts_engine(move |engine| {
            let e = engine.to_string();
            {
                let mut p = pr.lock().unwrap();
                p.tts_engine = e.clone();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_tts_engine(e.into());
            }
        });
    }
    {
        let pr = prefs.clone();
        let ui_w = ui.as_weak();
        ui.on_test_voice_reply(move || {
            let (engine, rate_pct) = {
                let p = pr.lock().unwrap();
                (p.tts_engine.clone(), p.tts_rate_pct as i32)
            };
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_stt_feedback(
                    if engine == "openai" {
                        "Generating OpenAI test speech…"
                    } else {
                        "Playing local Windows Speech test…"
                    }
                    .into(),
                );
            }
            thread::spawn(move || {
                let msg = play_windows_tts_test(rate_pct);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_stt_feedback(msg.into());
                    }
                });
            });
        });
    }
    {
        let cancel_dl = stt_cancel.clone();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let rebind = rebind_voice_route.clone();
        let ui_w = ui.as_weak();
        ui.on_download_stt_model(move |id| {
            let id_s = id.to_string();
            cancel_dl.store(false, Ordering::Release);
            let cancel_t = cancel_dl.clone();
            let pr_t = pr.clone();
            let pp_t = pp.clone();
            let rebind_t = rebind.clone();
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_stt_feedback(format!("Starting download for {id_s}…").into());
            }
            thread::spawn(move || {
                let id_for_cb = id_s.clone();
                let w_prog = w.clone();
                let res =
                    crate::ui::stt_models::download_model_blocking(&id_s, cancel_t, move |pct| {
                        let id_p = id_for_cb.clone();
                        let w_p = w_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w_p.upgrade() {
                                u.set_local_stt_models(ModelRc::new(VecModel::from(
                                    build_local_stt_rows("", Some((&id_p, pct))),
                                )));
                            }
                        });
                    });
                let (active_after, voice_local_after) = match &res {
                    Ok(_) => {
                        let mut p = pr_t.lock().unwrap();
                        p.local_stt_model = id_s.clone();
                        p.voice_stays_local = true;
                        p.live_mode = false;
                        let _ = p.save_to(&pp_t);
                        drop(p);
                        rebind_t();
                        (id_s.clone(), true)
                    }
                    Err(_) => {
                        let p = pr_t.lock().unwrap();
                        let active = if p.voice_stays_local {
                            p.local_stt_model.clone()
                        } else {
                            String::new()
                        };
                        (active, p.voice_stays_local)
                    }
                };
                let msg = match res {
                    Ok(path) => format!("Downloaded to {}", path.display()),
                    Err(e) => format!("Download stopped: {e}"),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_voice_stays_local(voice_local_after);
                        u.set_stt_feedback(msg.into());
                        u.set_local_stt_models(ModelRc::new(VecModel::from(build_local_stt_rows(
                            &active_after,
                            None,
                        ))));
                    }
                });
            });
        });
    }
    {
        let cancel_btn = stt_cancel;
        ui.on_cancel_stt_download(move || {
            cancel_btn.store(true, Ordering::Release);
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let rebind = rebind_voice_route.clone();
        let ui_w = ui.as_weak();
        ui.on_use_stt_model(move |id| {
            let id_s = id.to_string();
            {
                let mut p = pr.lock().unwrap();
                p.local_stt_model = id_s.clone();
                p.voice_stays_local = !id_s.is_empty();
                if !id_s.is_empty() {
                    p.live_mode = false;
                }
                let _ = p.save_to(&pp);
            }
            rebind();
            if let Some(u) = ui_w.upgrade() {
                u.set_voice_stays_local(!id_s.is_empty());
                u.set_stt_feedback(format!("Selected local STT model: {id_s}").into());
                u.set_local_stt_models(ModelRc::new(VecModel::from(build_local_stt_rows(
                    &id_s, None,
                ))));
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let rebind = rebind_voice_route.clone();
        let ui_w = ui.as_weak();
        ui.on_remove_stt_model(move |id| {
            let id_s = id.to_string();
            let mut cleared = false;
            let msg = match crate::ui::stt_models::remove_model(&id_s) {
                Ok(()) => {
                    let mut p = pr.lock().unwrap();
                    if p.local_stt_model == id_s {
                        p.local_stt_model.clear();
                        p.voice_stays_local = false;
                        let _ = p.save_to(&pp);
                        cleared = true;
                    }
                    format!("Removed {id_s}.")
                }
                Err(e) => e,
            };
            if cleared {
                rebind();
            }
            let (active_id, voice_local) = {
                let p = pr.lock().unwrap();
                let active = if p.voice_stays_local {
                    p.local_stt_model.clone()
                } else {
                    String::new()
                };
                (active, p.voice_stays_local)
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_voice_stays_local(voice_local);
                u.set_stt_feedback(msg.into());
                u.set_local_stt_models(ModelRc::new(VecModel::from(build_local_stt_rows(
                    &active_id, None,
                ))));
            }
        });
    }
    {
        let pr = prefs.clone();
        let ui_w = ui.as_weak();
        ui.on_scan_stt_models(move || {
            let active_id = {
                let p = pr.lock().unwrap();
                if p.voice_stays_local {
                    p.local_stt_model.clone()
                } else {
                    String::new()
                }
            };
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_stt_feedback("Scanning local model folders and caches…".into());
            }
            thread::spawn(move || {
                let (_ok, stt_msg) = crate::ui::stt_models::detect_python_stt_runtime();
                let summary = summarize_local_stt_scan();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_stt_runtime_status(stt_msg.into());
                        u.set_stt_feedback(summary.into());
                        u.set_local_stt_models(ModelRc::new(VecModel::from(build_local_stt_rows(
                            &active_id, None,
                        ))));
                    }
                });
            });
        });
    }

    let cursor_overlay = crate::ui::cursor_win32::spawn_cursor_overlay();
    #[cfg(windows)]
    ui_instance_guard.start_show_listener(ui.as_weak());
    tlog("entering event loop (run_event_loop_until_quit)");
    let _keep_setup_alive = setup_slot;
    ui.show()?;
    slint::run_event_loop_until_quit()?;
    cursor_overlay.quit();
    stop_flag.store(true, Ordering::Relaxed);
    #[cfg(windows)]
    signal_win32_message_loops();
    #[cfg(windows)]
    if let Some(ref s) = surface {
        s.quit();
    }
    tray.shutdown();
    #[cfg(windows)]
    drop(ui_instance_guard);
    Ok(())
}

pub(crate) fn map_control_status_to_mic_state(state: &str) -> super::state::MicState {
    match state {
        "listening" => super::state::MicState::Listening,
        "transcribing" => super::state::MicState::Transcribing,
        "speaking" => super::state::MicState::Speaking,
        "ready" | "muted" | "stopped" => super::state::MicState::Off,
        "planning" | "acting" => super::state::MicState::Thinking,
        "confirm" | "waiting" => super::state::MicState::Asking,
        "done" => super::state::MicState::Done,
        "error" | "failed" => super::state::MicState::Error,
        _ => super::state::MicState::Off,
    }
}

fn build_local_stt_rows(
    active_id: &str,
    downloading: Option<(&str, u8)>,
) -> Vec<crate::ui::LocalSttRow> {
    crate::ui::stt_models::LOCAL_STT_MODELS
        .iter()
        .map(|m| {
            let state = if let Some((_, pct)) = downloading.filter(|(id, _)| *id == m.id) {
                crate::ui::stt_models::SttInstallState::Downloading(pct)
            } else {
                crate::ui::stt_models::check_installed(m)
            };
            let is_ready = matches!(state, crate::ui::stt_models::SttInstallState::Ready);
            let is_partial = matches!(state, crate::ui::stt_models::SttInstallState::Partial(_));
            let (is_downloading, progress_pct) = match state {
                crate::ui::stt_models::SttInstallState::Downloading(p) => (true, p as i32),
                _ => (false, 0),
            };
            crate::ui::LocalSttRow {
                id: m.id.into(),
                name: m.name.into(),
                size_label: m.size_label.into(),
                note: m.note.into(),
                recommended: m.recommended,
                state_label: state.label().into(),
                is_ready,
                is_partial,
                is_downloading,
                progress_pct,
                active: is_ready && active_id == m.id,
            }
        })
        .collect()
}

fn summarize_local_stt_scan() -> String {
    let mut ready = 0usize;
    let mut partials: Vec<String> = Vec::new();
    for m in crate::ui::stt_models::LOCAL_STT_MODELS {
        match crate::ui::stt_models::check_installed(m) {
            crate::ui::stt_models::SttInstallState::Ready => ready += 1,
            crate::ui::stt_models::SttInstallState::Partial(bytes) => {
                let mb = (bytes / (1024 * 1024)).max(1);
                partials.push(format!("{} ({mb} MB)", m.name));
            }
            _ => {}
        }
    }
    if ready == 0 && partials.is_empty() {
        "Scan complete — no local speech models found yet.".into()
    } else if partials.is_empty() {
        format!("Scan complete — {ready} installed model(s) ready.")
    } else {
        format!(
            "Scan complete — {ready} ready; partial download(s): {} — click Resume.",
            partials.join(", ")
        )
    }
}

fn validate_browser_url(url: &str) -> Result<(), String> {
    if url.is_empty()
        || url.contains('\0')
        || url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("invalid URL".into());
    }
    let is_loopback_http =
        url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:");
    if !(url.starts_with("https://") || is_loopback_http) {
        return Err("unsupported URL scheme".into());
    }
    Ok(())
}

#[expect(
    dead_code,
    reason = "WIP clipboard fallback helper preserved in dirty app.rs"
)]
fn copy_utf8_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        // Local non-desktop UI helper: copy UTF-8 text to clipboard (no secrets in argv/logs).
        let Ok(mut child) = Command::new("clip.exe")
            .creation_flags(0x0800_0000)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        child.wait().is_ok_and(|s| s.success())
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}

/// Launch `url` in the system default browser without exposing `url` in logs or errors.
fn open_url_in_default_browser(url: &str) -> Result<(), String> {
    validate_browser_url(url)?;
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr::null;
        use std::ptr::null_mut;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let op: Vec<u16> = OsStr::new("open").encode_wide().chain([0]).collect();
        let target: Vec<u16> = OsStr::new(url).encode_wide().chain([0]).collect();
        let ret = unsafe {
            ShellExecuteW(
                null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        if ret <= 32 {
            return Err(format!("ShellExecuteW error code {ret}"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        // Local non-desktop UI helper: open validated browser URL (URL omitted from errors/logs).
        let status = std::process::Command::new("xdg-open")
            .arg(url)
            .status()
            .map_err(|e| format!("launcher error: {e}"))?;
        if !status.success() {
            return Err(format!("launcher exited with {status}"));
        }
        Ok(())
    }
}

fn tts_rate_from_pct(rate_pct: i32) -> (i32, f32) {
    // Map UI slider percentage (-50..=100, default 0) to:
    // - Windows System.Speech Rate (-10..=10)
    // - OpenAI speech speed (0.25..=4.0, default 1.0)
    let clamped = rate_pct.clamp(-50, 100);
    let win_rate = ((clamped as f32) / 10.0).round().clamp(-10.0, 10.0) as i32;
    let openai_speed = (1.0 + clamped as f32 / 100.0).clamp(0.5, 2.0);
    (win_rate, openai_speed)
}

fn play_windows_tts_test(rate_pct: i32) -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        let (win_rate, _) = tts_rate_from_pct(rate_pct);
        let script = format!(
            "try {{ \
                Add-Type -AssemblyName System.Speech -ErrorAction Stop; \
                $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
                $s.SetOutputToDefaultAudioDevice(); \
                $s.Rate = {win_rate}; \
                $s.Speak('Aries speech output is working.'); \
                $s.Dispose(); \
                Write-Output 'System.Speech' \
            }} catch {{ \
                try {{ \
                    $v = New-Object -ComObject SAPI.SpVoice; \
                    $v.Rate = {win_rate}; \
                    $v.Speak('Aries speech output is working.') | Out-Null; \
                    Write-Output 'SAPI.SpVoice' \
                }} catch {{ \
                    [Console]::Error.WriteLine($_.Exception.Message); \
                    exit 1 \
                }} \
            }}"
        );
        // Local non-desktop UI helper: local speech synthesis test (no secrets in argv/logs).
        match Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(0x0800_0000)
            .output()
        {
            Ok(out) if out.status.success() => {
                let backend = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let label = if backend.is_empty() {
                    "Windows Speech"
                } else {
                    backend.as_str()
                };
                format!("Played local test reply via {label}.")
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let short = if err.is_empty() {
                    format!("exit code {:?}", out.status.code())
                } else {
                    err.chars().take(180).collect()
                };
                format!("Could not play local test reply: {short}")
            }
            Err(e) => format!("Could not launch PowerShell for speech test: {e}"),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = rate_pct;
        "Local Windows Speech test is only available on Windows.".into()
    }
}

#[cfg(windows)]
pub struct UiInstanceGuard {
    mutex_raw: isize,
    show_event_raw: isize,
    stop: Arc<AtomicBool>,
    waiter: Option<thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl UiInstanceGuard {
    fn start_show_listener(&mut self, ui_w: slint::Weak<MainWindow>) {
        if self.show_event_raw == 0 || self.waiter.is_some() {
            return;
        }
        let ev_raw = self.show_event_raw;
        let stop = self.stop.clone();
        self.waiter = thread::Builder::new()
            .name("aries-single-instance".into())
            .spawn(move || {
                use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
                use windows_sys::Win32::System::Threading::WaitForSingleObject;
                let ev = ev_raw as HANDLE;
                while !stop.load(Ordering::Acquire) {
                    let rc = unsafe { WaitForSingleObject(ev, 250) };
                    if rc == WAIT_OBJECT_0 && !stop.load(Ordering::Acquire) {
                        let w = ui_w.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w.upgrade() {
                                u.window().set_minimized(false);
                                let _ = u.show();
                            }
                        });
                    }
                }
            })
            .ok();
    }
}

#[cfg(windows)]
impl Drop for UiInstanceGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::Threading::SetEvent;
        self.stop.store(true, Ordering::Release);
        if self.show_event_raw != 0 {
            unsafe {
                SetEvent(self.show_event_raw as HANDLE);
            }
        }
        if let Some(h) = self.waiter.take() {
            let _ = h.join();
        }
        unsafe {
            if self.show_event_raw != 0 {
                CloseHandle(self.show_event_raw as HANDLE);
            }
            if self.mutex_raw != 0 {
                CloseHandle(self.mutex_raw as HANDLE);
            }
        }
    }
}

#[cfg(windows)]
pub fn acquire_default_ui_instance_guard() -> Option<UiInstanceGuard> {
    acquire_ui_instance_guard(
        "Local\\Aries.DesktopUi.SingleInstance",
        "Local\\Aries.DesktopUi.ShowEvent",
    )
}

#[cfg(windows)]
fn acquire_ui_instance_guard(mutex_name: &str, show_event_name: &str) -> Option<UiInstanceGuard> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent,
    };

    let m_w: Vec<u16> = OsStr::new(mutex_name).encode_wide().chain([0]).collect();
    let e_w: Vec<u16> = OsStr::new(show_event_name)
        .encode_wide()
        .chain([0])
        .collect();
    let mutex = unsafe { CreateMutexW(null(), 0, m_w.as_ptr()) };
    if mutex.is_null() {
        return None;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let ev = OpenEventW(EVENT_MODIFY_STATE, 0, e_w.as_ptr());
            if !ev.is_null() {
                SetEvent(ev);
                CloseHandle(ev);
            }
            CloseHandle(mutex);
        }
        return None;
    }
    let show_event = unsafe { CreateEventW(null(), 0, 0, e_w.as_ptr()) };
    Some(UiInstanceGuard {
        mutex_raw: mutex as isize,
        show_event_raw: show_event as isize,
        stop: Arc::new(AtomicBool::new(false)),
        waiter: None,
    })
}

/// Accumulates raw streamed `SessionEvent::Text` deltas per turn without
/// trimming individual chunks (preserving spaces between tokens), and coordinates
/// with `UiOverlayEvent::Reply` so neither duplicates nor clobbers the other.
#[derive(Default)]
struct StreamedReplyAccumulator {
    raw: String,
    overlay_answered: bool,
    emitted_streamed: bool,
}

impl StreamedReplyAccumulator {
    fn push_delta(&mut self, delta: &str) -> Option<String> {
        if self.overlay_answered || delta.is_empty() {
            return None;
        }
        self.raw.push_str(delta);
        let trimmed = self.raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.emitted_streamed = true;
        Some(trimmed.to_string())
    }

    fn record_overlay_reply(&mut self, is_final: bool) {
        self.overlay_answered = true;
        if is_final {
            self.raw.clear();
            self.emitted_streamed = false;
        }
    }

    /// End the current turn and reset state. Returns `true` when the Pill/UI
    /// showed streamed deltas directly (without a final `UiOverlayEvent::Reply`).
    fn finish_turn(&mut self) -> bool {
        let should_clear_pill = self.emitted_streamed && !self.overlay_answered;
        self.reset();
        should_clear_pill
    }

    fn reset(&mut self) {
        self.raw.clear();
        self.overlay_answered = false;
        self.emitted_streamed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::permission::ModeSwitchError;

    #[cfg(windows)]
    #[test]
    fn single_instance_guard_blocks_second_copy_and_releases_on_drop() {
        let uid = uuid::Uuid::new_v4();
        let mname = format!("Local\\Aries.TestUiMutex.{uid}");
        let ename = format!("Local\\Aries.TestUiEvent.{uid}");
        let first = acquire_ui_instance_guard(&mname, &ename);
        assert!(first.is_some());
        let second = acquire_ui_instance_guard(&mname, &ename);
        assert!(second.is_none());
        drop(first);
        let third = acquire_ui_instance_guard(&mname, &ename);
        assert!(third.is_some());
    }

    #[test]
    fn browser_url_validator_allows_only_http_schemes() {
        assert!(validate_browser_url("https://auth.openai.com/api/accounts/authorize").is_ok());
        assert!(validate_browser_url("http://127.0.0.1:41234/auth/callback").is_ok());
        assert!(validate_browser_url("http://example.com/").is_err());
        assert!(validate_browser_url("https://example.com/a b").is_err());
        assert!(validate_browser_url("https://example.com/\r\n").is_err());
        assert!(validate_browser_url("").is_err());
        assert!(validate_browser_url("javascript:alert(1)").is_err());
        assert!(validate_browser_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_browser_url("https://example.com/\0bad").is_err());
    }

    #[test]
    fn tts_rate_mapping_clamps_safely() {
        assert_eq!(tts_rate_from_pct(0), (0, 1.0));
        assert_eq!(tts_rate_from_pct(-100), (-5, 0.5));
        assert_eq!(tts_rate_from_pct(200), (10, 2.0));
    }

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
    fn confirm_card_formatter_produces_short_plain_copy() {
        let (title, reason) = format_confirm_card("Press Ctrl+w", "Sending", false);
        assert_eq!(title, "Press Ctrl+w?");
        assert!(reason.to_ascii_lowercase().contains("closes"));

        let (pw_t, pw_r) = format_confirm_card("Type secret", "Credentials", true);
        assert_eq!(pw_t, "Can't type passwords");
        assert!(pw_r.to_ascii_lowercase().contains("password"));
    }

    #[test]
    fn reconcile_provider_and_model_eliminates_cross_provider_leaks() {
        let toml = include_str!("../../config/models.toml");
        assert_eq!(
            reconcile_provider_and_model(toml, "gemini_live", Some("gpt-6-luna"), None),
            "gemini-live-1"
        );
        assert_eq!(
            reconcile_provider_and_model(
                toml,
                "chatgpt_siwc",
                Some("gpt-6.2-sol"),
                Some("gpt-6-luna")
            ),
            "gpt-6-luna"
        );
        assert_eq!(
            reconcile_provider_and_model(toml, "chatgpt_siwc", None, None),
            "gpt-6-luna"
        );
        assert_eq!(
            reconcile_provider_and_model(toml, "chatgpt_siwc", Some("gemini-live-1"), None),
            "gpt-6-luna"
        );
        assert_eq!(
            reconcile_provider_and_model(toml, "gemini", Some("gemini-3.5-flash"), None),
            "gemini-3.5-flash"
        );
    }

    #[test]
    fn provider_lookup_reads_real_models_toml() {
        let toml_text = include_str!("../../config/models.toml");
        let (url, cred) = provider_base_url(toml_text, "gemini").expect("gemini entry");
        assert!(url.starts_with("https://"));
        assert_eq!(cred.as_deref(), Some("GEMINI_API_KEY"));
    }

    #[test]
    fn control_status_maps_to_expected_mic_states() {
        use crate::ui::state::MicState;
        assert_eq!(
            map_control_status_to_mic_state("listening"),
            MicState::Listening
        );
        assert_eq!(
            map_control_status_to_mic_state("transcribing"),
            MicState::Transcribing
        );
        assert_eq!(
            map_control_status_to_mic_state("speaking"),
            MicState::Speaking
        );
        assert_eq!(
            map_control_status_to_mic_state("planning"),
            MicState::Thinking
        );
        assert_eq!(
            map_control_status_to_mic_state("acting"),
            MicState::Thinking
        );
        assert_eq!(map_control_status_to_mic_state("confirm"), MicState::Asking);
        assert_eq!(map_control_status_to_mic_state("done"), MicState::Done);
        assert_eq!(map_control_status_to_mic_state("error"), MicState::Error);
        assert_eq!(map_control_status_to_mic_state("failed"), MicState::Error);
        assert_eq!(map_control_status_to_mic_state("ready"), MicState::Off);
        assert_eq!(map_control_status_to_mic_state("stopped"), MicState::Off);
        assert_eq!(map_control_status_to_mic_state("muted"), MicState::Off);
    }

    #[test]
    fn local_first_voice_routing_binds_loopback_stt_and_blocks_cloud_fallback() {
        let toml = include_str!("../../config/models.toml");
        assert!(is_local_ui_provider(toml, "ollama", None));
        assert!(is_local_ui_provider(toml, "lm_studio", None));
        assert!(!is_local_ui_provider(toml, "gemini_live", None));
        assert!(is_local_voice_route(
            toml,
            Some("ollama"),
            None,
            Some("http://127.0.0.1:8080/v1"),
            true
        ));
        // The "Voice stays on this PC" toggle is authoritative even for a local brain.
        assert!(!is_local_voice_route(
            toml,
            Some("ollama"),
            None,
            Some("http://127.0.0.1:8080/v1"),
            false
        ));
        assert!(!is_local_voice_route(
            toml,
            Some("ollama"),
            None,
            Some("https://api.openai.com/v1"),
            true
        ));
        assert!(!is_local_voice_route(
            toml,
            Some("gemini_live"),
            None,
            Some("http://127.0.0.1:8080/v1"),
            true
        ));

        let cfg = app_config_for_ui_selection_with_voice(
            toml,
            Some("ollama"),
            Some("gemma4:latest"),
            None,
            true,
            "whisper:small",
            Some("http://127.0.0.1:8080/v1"),
        )
        .unwrap();
        assert_eq!(cfg.routing.brain.provider(), "ollama");
        assert_eq!(cfg.routing.speech.provider(), "local_stt");
        let stt = cfg.providers.get("local_stt").unwrap();
        assert_eq!(stt.kind, "local-stt");
        assert_eq!(stt.model.as_deref(), Some("whisper-small"));
        assert!(stt.endpoint.is_none());

        // Non-loopback STT override must fail loudly instead of silently routing to cloud.
        let rejected = app_config_for_ui_selection_with_voice(
            toml,
            Some("ollama"),
            Some("gemma4:latest"),
            None,
            true,
            "whisper:small",
            Some("https://api.openai.com/v1"),
        );
        assert!(matches!(
            rejected,
            Err(crate::models::ModelError::Config(_))
        ));

        // No model selected keeps both disabled.
        let none_cfg = app_config_for_ui_selection_with_voice(
            toml,
            None,
            None,
            None,
            true,
            "whisper:small",
            None,
        )
        .unwrap();
        assert_eq!(none_cfg.routing.brain.provider(), "disabled");
        assert_eq!(none_cfg.routing.speech.provider(), "disabled");

        // Hosted brain with the toggle off keeps its own voice route, even with a saved model.
        let hosted = app_config_for_ui_selection_with_voice(
            toml,
            Some("gemini_live"),
            Some("gemini-live-1"),
            None,
            false,
            "whisper:small",
            None,
        )
        .unwrap();
        assert_eq!(hosted.routing.speech.provider(), "passthrough");

        // All text brains use local in-process STT even when "Voice stays on this PC" is off.
        let local_off = app_config_for_ui_selection_with_voice(
            toml,
            Some("ollama"),
            Some("gemma4:latest"),
            None,
            false,
            "whisper:small",
            Some("http://127.0.0.1:8080/v1"),
        )
        .unwrap();
        assert_eq!(local_off.routing.brain.provider(), "ollama");
        assert_eq!(local_off.routing.speech.provider(), "local_stt");
        assert!(local_off.providers.contains_key("local_stt"));
    }

    #[test]
    fn streamed_reply_accumulator_preserves_spaces_resets_and_yields_to_overlay() {
        let mut acc = StreamedReplyAccumulator::default();
        assert_eq!(acc.push_delta("   "), None);
        assert_eq!(acc.push_delta("Hello"), Some("Hello".into()));
        assert_eq!(acc.push_delta(" "), Some("Hello".into()));
        assert_eq!(acc.push_delta("world!"), Some("Hello world!".into()));
        assert!(acc.finish_turn());
        assert_eq!(acc.push_delta("Next"), Some("Next".into()));
        acc.record_overlay_reply(true);
        assert_eq!(acc.push_delta("late delta"), None);
        assert!(!acc.finish_turn());
        assert_eq!(acc.push_delta("Fresh turn"), Some("Fresh turn".into()));
        acc.reset();
        assert_eq!(acc.push_delta("After reset"), Some("After reset".into()));
    }

    #[test]
    fn attach_cloud_stt_fallback_respects_local_and_passthrough_and_wires_gemini_stt() {
        use crate::config::{CredentialsStore, ProviderConfig, SecretSource, SecretValue};
        use crate::models::ModelError;

        struct MapCreds(&'static str);
        impl CredentialsStore for MapCreds {
            fn resolve(
                &self,
                provider: &ProviderConfig,
            ) -> Result<(Option<SecretValue>, SecretSource), ModelError> {
                if provider.credential_name.as_deref() == Some(self.0) {
                    Ok((
                        Some(SecretValue::new("fake")),
                        SecretSource::CredentialsFile,
                    ))
                } else {
                    Ok((None, SecretSource::Keyless))
                }
            }
            fn store(&self, _: &str, _: &SecretValue) -> Result<(), ModelError> {
                Ok(())
            }
            fn remove(&self, _: &str) -> Result<(), ModelError> {
                Ok(())
            }
        }

        let toml = include_str!("../../config/models.toml");
        // HTTP brain (ChatGPT SIWC) with voice_stays_local=false uses local_stt and NEVER attaches cloud STT fallback.
        let mut cfg = app_config_for_ui_selection_with_voice(
            toml,
            Some("chatgpt_siwc"),
            Some("gpt-6-luna"),
            None,
            false,
            "",
            None,
        )
        .unwrap();
        assert_eq!(cfg.routing.speech.provider(), "local_stt");
        attach_cloud_stt_fallback(&mut cfg, &MapCreds("GEMINI_API_KEY"));
        assert_eq!(cfg.routing.speech.provider(), "local_stt");

        // Native realtime voice stays passthrough (never overwritten).
        let mut live = app_config_for_ui_selection_with_voice(
            toml,
            Some("gemini_live"),
            Some("gemini-live-1"),
            None,
            false,
            "",
            None,
        )
        .unwrap();
        attach_cloud_stt_fallback(&mut live, &MapCreds("GEMINI_API_KEY"));
        assert_eq!(live.routing.speech.provider(), "passthrough");

        // Local privacy mode stays local_stt (never overwritten).
        let mut local = app_config_for_ui_selection_with_voice(
            toml,
            Some("chatgpt_siwc"),
            Some("gpt-6-luna"),
            None,
            true,
            "whisper:small",
            None,
        )
        .unwrap();
        attach_cloud_stt_fallback(&mut local, &MapCreds("GEMINI_API_KEY"));
        assert_eq!(local.routing.speech.provider(), "local_stt");
    }

    #[test]
    fn speech_route_notice_explains_missing_stt_route_unless_one_is_wired() {
        use crate::config::{CredentialsStore, ProviderConfig, SecretSource, SecretValue};
        use crate::models::ModelError;

        struct NoCreds;
        impl CredentialsStore for NoCreds {
            fn resolve(
                &self,
                _: &ProviderConfig,
            ) -> Result<(Option<SecretValue>, SecretSource), ModelError> {
                Ok((None, SecretSource::Keyless))
            }
            fn store(&self, _: &str, _: &SecretValue) -> Result<(), ModelError> {
                Ok(())
            }
            fn remove(&self, _: &str) -> Result<(), ModelError> {
                Ok(())
            }
        }
        struct MapCreds(&'static str);
        impl CredentialsStore for MapCreds {
            fn resolve(
                &self,
                provider: &ProviderConfig,
            ) -> Result<(Option<SecretValue>, SecretSource), ModelError> {
                if provider.credential_name.as_deref() == Some(self.0) {
                    Ok((
                        Some(SecretValue::new("fake")),
                        SecretSource::CredentialsFile,
                    ))
                } else {
                    Ok((None, SecretSource::Keyless))
                }
            }
            fn store(&self, _: &str, _: &SecretValue) -> Result<(), ModelError> {
                Ok(())
            }
            fn remove(&self, _: &str) -> Result<(), ModelError> {
                Ok(())
            }
        }

        let toml = include_str!("../../config/models.toml");

        // Hosted text brain always routes speech through local_stt, so no cloud STT notice is emitted.
        let mut cfg = app_config_for_ui_selection_with_voice(
            toml,
            Some("chatgpt_siwc"),
            Some("gpt-6-luna"),
            None,
            false,
            "",
            None,
        )
        .unwrap();
        assert_eq!(cfg.routing.speech.provider(), "local_stt");
        attach_cloud_stt_fallback(&mut cfg, &NoCreds);
        assert!(speech_route_notice(&cfg, false).is_none());
        assert!(speech_route_notice(&cfg, true).is_none());

        // Even when a cloud key is present, STT remains local-only (never attaches cloud_stt).
        let mut wired = cfg.clone();
        attach_cloud_stt_fallback(&mut wired, &MapCreds("GEMINI_API_KEY"));
        assert_eq!(wired.routing.speech.provider(), "local_stt");
        assert!(speech_route_notice(&wired, false).is_none());

        // Disabled brain never shows a speech notice.
        let disabled =
            app_config_for_ui_selection_with_voice(toml, None, None, None, false, "", None)
                .unwrap();
        assert!(speech_route_notice(&disabled, false).is_none());
    }

    #[test]
    fn native_voice_detection_matches_realtime_adapters_only() {
        let toml = include_str!("../../config/models.toml");
        assert!(adapter_supports_native_voice("gemini-live"));
        assert!(adapter_supports_native_voice("openai-realtime"));
        assert!(adapter_supports_native_voice("qwen-omni-realtime"));
        assert!(!adapter_supports_native_voice("chatgpt-siwc"));
        assert!(!adapter_supports_native_voice("gemini-http"));
        assert!(!adapter_supports_native_voice("anthropic"));
        assert!(provider_supports_native_voice(toml, Some("gemini_live")));
        assert!(!provider_supports_native_voice(toml, Some("gemini")));
        assert!(!provider_supports_native_voice(toml, Some("chatgpt")));
        assert!(!provider_supports_native_voice(toml, Some("anthropic")));
        assert!(!provider_supports_native_voice(toml, None));
    }

    #[test]
    fn voice_error_text_classifier_matches_audio_failures_only() {
        assert!(is_voice_error_text("Microphone unavailable"));
        assert!(is_voice_error_text("Local STT connection refused"));
        assert!(is_voice_error_text("WASAPI stream error"));
        assert!(!is_voice_error_text("Action denied by permission gate"));
    }

    #[tokio::test]
    async fn voice_start_preserves_invalid_local_endpoint_error() {
        let config = app_config_for_ui_selection_with_voice(
            include_str!("../../config/models.toml"),
            Some("ollama"),
            Some("test-model"),
            None,
            true,
            "",
            Some("https://example.com/v1"),
        );
        let expected = match &config {
            Err(crate::models::ModelError::Config(err)) => err.clone(),
            _ => panic!("expected an invalid local endpoint"),
        };
        let error = preflight_voice_start(config).await.unwrap_err();
        assert!(matches!(error, crate::models::ModelError::Config(err) if err == expected));
    }

    #[cfg(windows)]
    #[test]
    fn win32_wait_wakes_immediately_on_signal() {
        use std::ptr::null;
        use windows_sys::Win32::{
            Foundation::{CloseHandle, HANDLE},
            System::Threading::{CreateEventW, SetEvent},
        };
        let ev = unsafe { CreateEventW(null(), 1, 0, null()) };
        assert!(!ev.is_null());
        let ev_raw = ev as isize;
        let t0 = std::time::Instant::now();
        let setter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            unsafe { SetEvent(ev_raw as HANDLE) };
        });
        let signaled = wait_for_stop_or_message(ev_raw, 400);
        let elapsed = t0.elapsed();
        let _ = setter.join();
        unsafe { CloseHandle(ev) };
        assert!(signaled, "expected signaled wakeup");
        assert!(elapsed < Duration::from_millis(150), "took {elapsed:?}");
    }
}
