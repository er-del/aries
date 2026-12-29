//! Real desktop UI launcher for `aries.exe` (`Command::Ui`).
//! Wires together:
//! - Frameless, per-pixel transparent, always-on-top `surface_win32` (Orb/Pill/Panel)
//!   opened on `Ctrl+Alt+Space` with cursor focused in the text box
//! - Real command executor (`executor.rs`) running instant commands (`"open Notepad"`,
//!   `"scroll down"`, `"minimize this"`, etc.) through `evaluate_permission_gate`,
//!   restoring previous foreground focus before acting, and logging to `telemetry/action_log-*.jsonl`
//! - Global `Ctrl+Alt+S` stop hotkey + `Stop` button + Tray `Stop`/`Pause`/`Resume`/`Quit`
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

use crate::ui::ScheduleRow;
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
    ConfirmPromptWindow, DEFAULT_COMMAND_BAR_HOTKEY, DEFAULT_STOP_HOTKEY, MainTab, MainWindow,
    SetupWizardWindow, SurfaceState,
    confirm::{ConfirmationController, TargetFingerprint},
    executor::{
        CommandOutcome, execute_surface_command, find_latest_telemetry_action_log, log_action,
        release_all_modifiers,
    },
    explain_hotkey_conflict,
    keys_vm::{
        KeyOpResult, has_provider_key, remove_provider_key, save_provider_key,
        test_provider_key_live,
    },
    main_vm::{load_action_log_file, load_providers_from_toml},
    memory_vm::MemoryViewModel,
    setup::{
        SetupWizardController, detect_local_endpoints, screenshot_decline_notice,
        set_hosted_screenshot_consent,
    },
    state::UiPreferences,
    surface_win32::{SurfaceEvent, SurfaceInit, SurfaceRecent, spawn_surface},
};

/// Read the active provider's real base URL and credential name from `config/models.toml`.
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

/// Real authenticated API-key test (checks key validity, not just HTTP reachability).
pub fn test_provider_http(provider_id: &str, toml_text: &str) -> Result<String, String> {
    let store = CredManStore::default();
    test_provider_key_live(provider_id, toml_text, &store)
}

/// Capture `(hwnd, title)` for the real foreground window, ignoring Aries's own windows.
pub fn capture_external_foreground() -> (Option<isize>, String) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return (None, "No foreground window".into());
        }
        let raw = hwnd as isize;
        if crate::desktop::win32::is_own_window_id(&format!("0x{:x}", raw as usize)) {
            return (None, String::new());
        }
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
pub fn read_foreground_window_summary() -> String {
    let (_, title) = capture_external_foreground();
    if title.is_empty() {
        "Active window".into()
    } else {
        title
    }
}

type EscapeStopCallback = Arc<dyn Fn() + Send + Sync>;
type EscapeStopSlot = Arc<Mutex<Option<EscapeStopCallback>>>;

/// Install lightweight Win32 `WH_KEYBOARD_LL` + `WH_MOUSE_LL` hooks so
/// `control::physical_gate` can attest real physical vs injected input.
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
                CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED,
                LLKHF_UP, LLMHF_INJECTED, LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT, PM_REMOVE,
                PeekMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
                WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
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
            if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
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
            let mut msg = MSG::default();
            while !stop_flag.load(Ordering::Relaxed) {
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {}
                thread::sleep(Duration::from_millis(16));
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
        Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, RegisterHotKey, UnregisterHotKey, VK_SPACE},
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
            let bar_ok = RegisterHotKey(
                std::ptr::null_mut(),
                HOTKEY_BAR_ID,
                MOD_CONTROL | MOD_ALT,
                u32::from(VK_SPACE),
            );
            let stop_ok = RegisterHotKey(
                std::ptr::null_mut(),
                HOTKEY_STOP_ID,
                MOD_CONTROL | MOD_ALT,
                b'S' as u32,
            );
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
                MOD_CONTROL | MOD_ALT,
                b'M' as u32,
            );
            let _ = tx.send(if stop_ok == 0 {
                Err(explain_hotkey_conflict(DEFAULT_STOP_HOTKEY))
            } else if mic_ok == 0 {
                Err(explain_hotkey_conflict(MIC_HOTKEY))
            } else {
                Ok(())
            });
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
                thread::sleep(Duration::from_millis(12));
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

const MIC_HOTKEY: &str = "Ctrl+Alt+M";

/// Config for the child runner. Voice keeps the Live session's duplex speech on.
fn runner_config(adapter: &str, model: &str, env_name: &str, voice: bool) -> String {
    let speech = if voice { "passthrough" } else { "disabled" };
    format!(
        "version = 1\n\n[providers.active]\nkind = \"{adapter}\"\nmodel = \"{model}\"\napi_key_env = \"{env_name}\"\n\n[routing]\nspeech = \"{speech}\"\nbrain = \"active\"\ndecide = \"local\"\nmotor = \"direct\"\nverify = \"os\"\n\n[control]\nexecution_mode = \"standard\"\nmodel_timeout_secs = 60\n"
    )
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

#[allow(dead_code)]
fn system_prefers_dark() -> bool {
    #[cfg(windows)]
    {
        !crate::desktop::Win32Desktop::system_uses_light_theme()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn provider_meta(toml_text: &str, provider_id: &str) -> (String, String, bool) {
    let val = toml::from_str::<toml::Value>(toml_text).ok();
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

fn build_provider_rows(toml_text: &str, active_id: &str) -> Vec<super::ProviderRow> {
    let store = CredManStore::default();
    let mut providers = load_providers_from_toml(toml_text, active_id);
    for p in &mut providers {
        if !p.is_local
            && let Some((_, Some(cred_name))) = provider_base_url(toml_text, p.id.as_str())
        {
            p.key_configured = has_provider_key(&store, &cred_name);
        }
    }
    providers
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

#[allow(clippy::too_many_arguments)]
fn spawn_setup_wizard(
    initial_dark: bool,
    toml_text: String,
    prefs: Arc<Mutex<UiPreferences>>,
    prefs_path: PathBuf,
    ui_w: slint::Weak<MainWindow>,
    active_provider_id: Arc<Mutex<String>>,
    has_provider_ready: Arc<AtomicBool>,
    #[cfg(windows)] surf_h: Option<super::surface_win32::SurfaceHandle>,
) -> Result<SetupWizardWindow, slint::PlatformError> {
    let sw = SetupWizardWindow::new()?;
    sw.set_dark_mode(initial_dark);
    let local = detect_local_endpoints();
    let local_text = if local.is_empty() {
        "No Ollama (11434) or LM Studio (1234) detected right now.".to_string()
    } else {
        let names: Vec<String> = local.iter().map(|(n, a)| format!("{n} at {a}")).collect();
        format!("Detected: {}", names.join(", "))
    };
    sw.set_local_detected(local_text.into());

    let sc = Arc::new(Mutex::new(SetupWizardController::default()));
    let picked_id = Arc::new(Mutex::new(active_provider_id.lock().unwrap().clone()));

    let sw_w = sw.as_weak();
    let sc_p = sc.clone();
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
        {
            let mut p = pr_p.lock().unwrap();
            p.active_provider = Some(id_s.clone());
            let _ = p.save_to(&pp_p);
        }
        let (pname, pmodel, plocal) = provider_meta(&toml_p, &id_s);
        if let Some(ui) = ui_p.upgrade() {
            ui.set_active_provider_id(id_s.as_str().into());
            ui.set_active_provider(pname.as_str().into());
            ui.set_active_model(pmodel.as_str().into());
            ui.set_active_is_local(plocal);
            ui.set_providers(ModelRc::new(VecModel::from(build_provider_rows(&toml_p, &id_s))));
        }
        #[cfg(windows)]
        if let Some(ref s) = surf_p {
            s.set_model(pname.clone(), plocal);
        }
        if let Some(w) = sw_w.upgrade() {
            w.set_selected_provider(pname.into());
            w.set_step_index(if is_local { 3 } else { 2 });
        }
    });

    let sw_w = sw.as_weak();
    let pid_k = picked_id.clone();
    let toml_k = toml_text.clone();
    let ui_k = ui_w.clone();
    let hpr_k = has_provider_ready.clone();
    sw.on_save_key(move |raw| {
        let raw_s = raw.to_string();
        let pid = pid_k.lock().unwrap().clone();
        let tc = toml_k.clone();
        let w = sw_w.clone();
        let ui_k = ui_k.clone();
        let hpr_k = hpr_k.clone();
        thread::spawn(move || {
            let cred_name = provider_base_url(&tc, &pid)
                .and_then(|(_, c)| c)
                .unwrap_or_else(|| format!("{}_API_KEY", pid.to_ascii_uppercase()));
            let store = CredManStore::default();
            let msg = match save_provider_key(&store, &pid, &cred_name, &raw_s) {
                KeyOpResult::Saved { masked, .. } => format!("Saved: {masked}"),
                KeyOpResult::Rejected(r) => r.to_string(),
                KeyOpResult::Failed(e) => e,
                KeyOpResult::Removed { .. } => "Removed".into(),
            };
            let rows = build_provider_rows(&tc, &pid);
            let ready = rows.iter().any(|p| p.key_configured || p.is_local);
            hpr_k.store(ready, Ordering::Release);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = w.upgrade() {
                    w.set_key_status(msg.into());
                }
                if let Some(ui) = ui_k.upgrade() {
                    ui.set_providers(ModelRc::new(VecModel::from(rows)));
                    ui.set_needs_setup(!ready);
                }
            });
        });
    });

    let sw_w = sw.as_weak();
    let pid_t = picked_id.clone();
    let toml_sw = toml_text.clone();
    sw.on_test_connection(move || {
        let tc = toml_sw.clone();
        let pid = pid_t.lock().unwrap().clone();
        let w = sw_w.clone();
        thread::spawn(move || {
            let msg = match test_provider_http(&pid, &tc) {
                Ok(ok) => ok,
                Err(e) => e,
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = w.upgrade() {
                    w.set_test_result(msg.into());
                }
            });
        });
    });

    let sw_w = sw.as_weak();
    sw.on_run_dry_run(move || {
        let fg = read_foreground_window_summary();
        if let Some(w) = sw_w.upgrade() {
            w.set_dry_run_action(
                format!("Would observe & plan for \"{fg}\" (dry run — 0 inputs sent)").into(),
            );
            w.set_dry_run_target(fg.into());
        }
    });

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
            w.set_consent_notice(
                if allow {
                    "Screenshots allowed for hosted provider."
                } else {
                    screenshot_decline_notice()
                }
                .into(),
            );
            w.set_step_index(6);
        }
    });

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

    let sw_w = sw.as_weak();
    let pr_f = prefs.clone();
    let pp_f = prefs_path.clone();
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

    let _ = sw.show();
    Ok(sw)
}

/// Launch the real Aries desktop app (`surface_win32` Orb/Pill/Panel, `MainWindow`,
/// `ConfirmPromptWindow`, first-run `SetupWizardWindow`, tray, global hotkeys, and physical-input hooks).
pub fn launch_desktop_ui() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let trace = std::env::var_os("ARIES_UI_TRACE").is_some();
    let tlog = |msg: &str| {
        if trace {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "[aries-ui] {msg}");
            let _ = std::io::stderr().flush();
        }
    };
    tlog("launch_desktop_ui start");
    #[cfg(windows)]
    let mut ui_instance_guard = match acquire_ui_instance_guard(
        "Local\\Aries.DesktopUi.SingleInstance",
        "Local\\Aries.DesktopUi.ShowEvent",
    ) {
        Some(g) => g,
        None => {
            tlog("existing Aries UI instance signaled; exiting duplicate");
            return Ok(());
        }
    };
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
    let initial_provider_id = prefs
        .lock()
        .unwrap()
        .active_provider
        .clone()
        .unwrap_or_else(|| "gemini".into());
    let active_provider_id = Arc::new(Mutex::new(initial_provider_id.clone()));
    let (init_pname, init_pmodel, init_plocal) = provider_meta(&toml_text, &initial_provider_id);
    let providers = build_provider_rows(&toml_text, &initial_provider_id);
    let has_provider_ready = Arc::new(AtomicBool::new(
        providers.iter().any(|p| p.key_configured || p.is_local),
    ));
    tlog(&format!("providers loaded: {}", providers.len()));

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
    let scheduler = Rc::new(RefCell::new(crate::ui::schedule::LocalScheduler::load_from(
        &schedule_path,
    )));

    let hotkey_label = prefs
        .lock()
        .unwrap()
        .command_bar_hotkey
        .clone()
        .unwrap_or_else(|| DEFAULT_COMMAND_BAR_HOTKEY.into());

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
    ui.set_memory_rows(ModelRc::new(VecModel::from(memory_vm.borrow().visible_rows())));
    // Initialize Freefall-inspired main menu settings, Helper/Decision model, STT catalog, and app notes
    let app_notes_path = crate::ui::app_notes::default_app_notes_path();
    let app_notes_store = Rc::new(RefCell::new(crate::ui::app_notes::AppNotesStore::load(
        &app_notes_path,
    )));
    let build_app_note_rows = |store: &crate::ui::app_notes::AppNotesStore| -> Vec<crate::ui::AppNoteRow> {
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
    let build_stt_rows = |active_id: &str, downloading: Option<(&str, u8)>| -> Vec<crate::ui::LocalSttRow> {
        build_local_stt_rows(active_id, downloading)
    };
    {
        let p = prefs.lock().unwrap();
        let deciders = crate::ui::main_vm::load_decider_providers_from_toml(
            &toml_text,
            &p.decider_provider,
        );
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
        ui.set_execution_style(p.execution_style.as_str().into());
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
        ui.set_live_mode(p.live_mode);
        ui.set_app_version(env!("CARGO_PKG_VERSION").into());
        ui.set_local_stt_models(ModelRc::new(VecModel::from(build_stt_rows(
            &p.local_stt_model,
            None,
        ))));
    }
    // Check Codex CLI & local Python STT runtime off the UI thread (zero startup freeze!)
    {
        let ui_w = ui.as_weak();
        thread::spawn(move || {
            let status = crate::ui::codex_plan::check_codex_status();
            let (_ok, stt_msg) = crate::ui::stt_models::detect_python_stt_runtime();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(u) = ui_w.upgrade() {
                    u.set_codex_usable(status.usable());
                    u.set_codex_can_sign_in(status.can_sign_in());
                    u.set_codex_status_text(status.summary().into());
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
        Arc<Mutex<Option<tokio::sync::oneshot::Sender<crate::overlay::confirm_pipe::ConfirmPipeReply>>>>,
    );
    #[derive(Clone)]
    struct PendingAction {
        command_text: String,
        target_hwnd: Option<isize>,
        target_title: String,
        controller: ConfirmationController,
        bridge: Option<(
            u64,
            u64,
            std::sync::mpsc::Sender<crate::overlay::bridge::BridgeCommand>,
        )>,
        mcp_reply: Option<McpReplySlot>,
        timer_attested: bool,
    }
    let active_confirm: Arc<Mutex<Option<PendingAction>>> = Arc::new(Mutex::new(None));

    // Listen for risky Ask-mode confirmations from standalone `aries mcp`.
    #[cfg(windows)]
    {
        let ac_mcp = active_confirm.clone();
        let conf_mcp = confirm.as_weak();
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
                let requester = format!("MCP: {}", req.client_name);
                let ctrl = ConfirmationController::new(
                    req.action_summary.clone(),
                    target,
                    crate::control::RiskCategory::Sending,
                    ActionSource::Mcp,
                    req.sensitive,
                    false,
                );
                let tx_slot = Arc::new(Mutex::new(Some(tx)));
                *ac_mcp.lock().unwrap() = Some(PendingAction {
                    command_text: String::new(),
                    target_hwnd: None,
                    target_title: req.target_window.clone(),
                    controller: ctrl.clone(),
                    bridge: None,
                    mcp_reply: Some((req.review_id, req.presentation_id, tx_slot)),
                    timer_attested: false,
                });
                let c_w = conf_mcp.clone();
                let category = req.category.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(c) = c_w.upgrade() {
                        c.invoke_cancel_allow_timer();
                        c.set_action_summary(ctrl.action_summary.as_str().into());
                        c.set_target_app(ctrl.target.app.as_str().into());
                        c.set_target_window(ctrl.target.window_title.as_str().into());
                        c.set_category_label(category.into());
                        c.set_requested_by(requester.into());
                        c.set_remaining_seconds(ctrl.remaining_seconds as i32);
                        c.set_password_refused(ctrl.password_refused);
                        c.set_decision_notice("".into());
                        let _ = c.show();
                        c.invoke_focus_deny();
                    }
                });
            },
        );
    }

    tlog("creating single system tray");
    // Real Win32 system tray (single instance shared across surface & main callbacks).
    let tray = platform_tray();
    let _ = tray.update(QuickPanel {
        active_route: Some(init_pname.clone()),
        ..Default::default()
    });
    tlog("tray created; spawning frameless surface");

    // Real frameless, transparent, always-on-top Orb/Pill/Panel window.
    #[cfg(windows)]
    let (surf_ev_tx, surf_ev_rx) = mpsc::channel::<SurfaceEvent>();
    #[cfg(windows)]
    let (init_orb_x, init_orb_y) = {
        let p = prefs.lock().unwrap();
        (p.orb_x, p.orb_y)
    };
    let manual_paused = Arc::new(AtomicBool::new(false));
    let active_model_child: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
    let active_model_tx: Arc<
        Mutex<Option<std::sync::mpsc::Sender<crate::overlay::bridge::BridgeCommand>>>,
    > = Arc::new(Mutex::new(None));
    #[cfg(windows)]
    let surface = spawn_surface(
        SurfaceInit {
            dark: initial_dark,
            full_mode: initial_full,
            model_label: init_pmodel.clone(),
            model_is_local: init_plocal,
            orb_x: init_orb_x,
            orb_y: init_orb_y,
            recents: load_recent_surface_items(&data_dir),
        },
        surf_ev_tx,
    );
    #[cfg(windows)]
    tlog(&format!("spawn_surface returned some={}", surface.is_some()));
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

    // Real Stop handler (used by Ctrl+Alt+S, single Escape, Stop button, and Tray Stop)
    let trigger_stop = {
        let tsf = task_stop_flag.clone();
        let at = active_task.clone();
        let mp = manual_paused.clone();
        let mc = active_model_child.clone();
        let mtx = active_model_tx.clone();
        let ac_stop = active_confirm.clone();
        let conf_stop = confirm.as_weak();
        let dd = data_dir.clone();
        let tray_stop = tray.clone();
        let init_route = init_pname.clone();
        #[cfg(windows)]
        let surf_h = surface.clone();
        let ui_w = ui.as_weak();
        let refresh = refresh_activity.clone();
        let mic_stop = mic_on.clone();
        let shared_mic_stop = shared_mic.clone();
        let gen_stop = mic_generation.clone();
        Arc::new(move || {
            gen_stop.fetch_add(1, Ordering::AcqRel);
            mic_stop.store(false, Ordering::Release);
            shared_mic_stop.set(super::state::MicState::Off);
            tsf.store(true, Ordering::Release);
            at.store(false, Ordering::Release);
            mp.store(false, Ordering::Release);
            super::executor::set_manual_paused(false);
            crate::control::physical_gate::clear_physical_key();
            crate::control::physical_gate::set_waiting_for_user(false);
            // Stop the child runner asynchronously so Stop/Esc never stalls the Slint UI thread.
            let mc_bg = mc.clone();
            let mtx_bg = mtx.clone();
            thread::spawn(move || stop_model_child_gracefully(&mc_bg, &mtx_bg));
            let _ = tray_stop.update(QuickPanel {
                active_route: Some(init_route.clone()),
                session_state: Some(crate::control::SessionState::Ready),
                ..Default::default()
            });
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
                    if let Some((rid, pid, tx)) = pending.bridge {
                        let _ = tx.send(crate::overlay::bridge::BridgeCommand::ConfirmResponse {
                            review_id: rid,
                            presentation_id: pid,
                            allow: false,
                            verified_physical: false,
                        });
                    }
                }
            }
            crate::overlay::hud_snapshot::set_aries_cursor(None);
            crate::overlay::hud_snapshot::set_action_highlight(None);
            release_all_modifiers();
            let mode = load_authorized_mode();
            log_action(
                &dd,
                ActionSource::Operator,
                mode,
                "stop",
                "Ctrl+Alt+S / Stop",
                None,
                ActionOutcome::Stopped,
                Some("Stopped by user".into()),
            );
            #[cfg(windows)]
            if let Some(ref s) = surf_h {
                s.set_status(
                    SurfaceState::Stopped,
                    "Stopped",
                    "Cancelled immediately. Held keys released.",
                );
            }
            let w = ui_w.clone();
            let cw = conf_stop.clone();
            let ref_fn = refresh.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(c) = cw.upgrade() {
                    let _ = c.hide();
                }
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
        let mtx = active_model_tx.clone();
        let tray_p = tray.clone();
        let route_p = init_pname.clone();
        #[cfg(windows)]
        let surf_p = surface.clone();
        Arc::new(move || {
            if !at.load(Ordering::Acquire) {
                return;
            }
            mp.store(true, Ordering::Release);
            super::executor::set_manual_paused(true);
            if let Some(tx) = mtx.lock().unwrap().as_ref() {
                let _ = tx.send(crate::overlay::bridge::BridgeCommand::Pause);
            }
            let _ = tray_p.update(QuickPanel {
                active_route: Some(route_p.clone()),
                session_state: Some(crate::control::SessionState::Paused),
                ..Default::default()
            });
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
        let mtx = active_model_tx.clone();
        let tray_r = tray.clone();
        let route_r = init_pname.clone();
        #[cfg(windows)]
        let surf_r = surface.clone();
        Arc::new(move || {
            let had_child = if let Some(tx) = mtx.lock().unwrap().as_ref() {
                tx.send(crate::overlay::bridge::BridgeCommand::Resume).is_ok()
            } else {
                false
            };
            mp.store(false, Ordering::Release);
            super::executor::set_manual_paused(false);
            let running = had_child || at.load(Ordering::Acquire);
            let _ = tray_r.update(QuickPanel {
                active_route: Some(route_r.clone()),
                session_state: Some(if running {
                    crate::control::SessionState::Running
                } else {
                    crate::control::SessionState::Ready
                }),
                ..Default::default()
            });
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

    // Real command dispatch worker (instant offline commands + delegated full model loop)
    #[cfg(windows)]
    let dispatch_cmd = {
        let surf_h = surface.clone();
        let conf_w = confirm.as_weak();
        let ac = active_confirm.clone();
        let dd = data_dir.clone();
        let hk = hotkey_label.clone();
        let tsf = task_stop_flag.clone();
        let at = active_task.clone();
        let mc = active_model_child.clone();
        let mtx = active_model_tx.clone();
        let hpr = has_provider_ready.clone();
        let ap_d = active_provider_id.clone();
        let toml_d = toml_text.clone();
        let pr_d = prefs.clone();
        let refresh = refresh_activity.clone();
        let ui_d = ui.as_weak();
        let mic_d = mic_on.clone();
        let shared_mic_d = shared_mic.clone();
        let gen_d = mic_generation.clone();
        move |text: String,
              target_hwnd: Option<isize>,
              target_title: String,
              approved_once: bool,
              voice: bool| {
            let my_generation = gen_d.fetch_add(1, Ordering::AcqRel) + 1;
            mic_d.store(voice, Ordering::Release);
            let next_mic = if voice {
                super::state::MicState::Listening
            } else {
                super::state::MicState::Off
            };
            shared_mic_d.set(next_mic);
            if let Some(ref s) = surf_h {
                s.set_mic_state(next_mic);
            }
            if let Some(ui) = ui_d.upgrade() {
                ui.set_mic_on(voice);
                ui.set_mic_state(if voice { "Starting…" } else { "" }.into());
            }
            // Signal any in-flight model task to stop immediately WITHOUT blocking the UI thread.
            // The worker thread waits for clean teardown before spawning the replacement runner.
            if let Some(tx) = mtx.lock().unwrap().take() {
                let _ = tx.send(crate::overlay::bridge::BridgeCommand::Stop);
                let _ = tx.send(crate::overlay::bridge::BridgeCommand::Quit);
            }
            tsf.store(false, Ordering::Release);
            at.store(true, Ordering::Release);
            if let Some(ref s) = surf_h {
                s.set_status(
                    SurfaceState::Acting,
                    if voice { "Starting mic…" } else { "Working…" },
                    &text,
                );
            }
            let ui_bg = ui_d.clone();
            let mic_bg = mic_d.clone();
            let shared_mic_bg = shared_mic_d.clone();
            let gen_bg = gen_d.clone();
            let s_bg = surf_h.clone();
            let c_bg = conf_w.clone();
            let ac_bg = ac.clone();
            let dd_bg = dd.clone();
            let hk_bg = hk.clone();
            let tsf_bg = tsf.clone();
            let at_bg = at.clone();
            let mc_bg = mc.clone();
            let mtx_bg = mtx.clone();
            let ready = hpr.load(Ordering::Relaxed);
            let ap_bg = ap_d.clone();
            let toml_bg = toml_d.clone();
            let pr_bg = pr_d.clone();
            let ref_bg = refresh.clone();
            thread::spawn(move || {
                // Ensure any previous child exits before launching the replacement runner
                // (runs on the worker thread so the UI thread never blocks).
                stop_model_child_gracefully(&mc_bg, &mtx_bg);
                if gen_bg.load(Ordering::Acquire) != my_generation {
                    return;
                }
                let outcome = if voice {
                    CommandOutcome::DelegateModel {
                        prompt: String::new(),
                    }
                } else {
                    execute_surface_command(
                        &text,
                        target_hwnd,
                        &target_title,
                        &hk_bg,
                        DEFAULT_STOP_HOTKEY,
                        &dd_bg,
                        &tsf_bg,
                        approved_once,
                        ready,
                    )
                };
                if let CommandOutcome::DelegateModel { prompt } = outcome {
                    let s_ev = s_bg.clone();
                    let c_ev = c_bg.clone();
                    let ac_ev = ac_bg.clone();
                    let cmd_tx_cb = mtx_bg.clone();
                    let ui_ev = ui_bg.clone();
                    let sm_ev = shared_mic_bg.clone();
                    let provider = if voice {
                        "gemini_live".to_string()
                    } else {
                        ap_bg.lock().unwrap().clone()
                    };
                    // Extract prefs in a short block and drop the MutexGuard BEFORE calling
                    // run_model_task_from_pill (previously caused a guaranteed same-thread
                    // self-deadlock on pr_bg, freezing the entire UI on mic activation!).
                    let (custom_instructions, silence_duration_ms) = {
                        let p = pr_bg.lock().unwrap();
                        (p.custom_instructions.clone(), p.silence_duration_ms)
                    };
                    let res = run_model_task_from_pill(
                        &prompt,
                        voice,
                        &provider,
                        &toml_bg,
                        &custom_instructions,
                        silence_duration_ms,
                        &dd_bg,
                        &tsf_bg,
                        &mc_bg,
                        &mtx_bg,
                        move |ev| {
                            use crate::overlay::bridge::BridgeEvent;
                            match ev {
                                BridgeEvent::ConfirmRequest {
                                    review_id,
                                    presentation_id,
                                    action_summary,
                                    target_app,
                                    target_window,
                                    sensitive,
                                } => {
                                    let reply_tx = cmd_tx_cb.lock().unwrap().clone();
                                    let Some(tx) = reply_tx else { return };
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
                                        crate::control::RiskCategory::Sending,
                                        ActionSource::Model,
                                        sensitive,
                                        false,
                                    );
                                    *ac_ev.lock().unwrap() = Some(PendingAction {
                                        command_text: String::new(),
                                        target_hwnd: None,
                                        target_title: target_window,
                                        controller: ctrl.clone(),
                                        bridge: Some((review_id, presentation_id, tx)),
                                        mcp_reply: None,
                                        timer_attested: false,
                                    });
                                    let s_c = s_ev.clone();
                                    let c_c = c_ev.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(ref s) = s_c {
                                            s.set_status(
                                                SurfaceState::WaitingConfirmation,
                                                "Waiting for confirmation",
                                                "Review the confirmation window (Deny is focused).",
                                            );
                                        }
                                        if let Some(c) = c_c.upgrade() {
                                            c.invoke_cancel_allow_timer();
                                            c.set_action_summary(ctrl.action_summary.as_str().into());
                                            c.set_target_app(ctrl.target.app.as_str().into());
                                            c.set_target_window(ctrl.target.window_title.as_str().into());
                                            c.set_category_label("Ask mode confirmation".into());
                                            c.set_requested_by(ctrl.source_label().into());
                                            c.set_remaining_seconds(ctrl.remaining_seconds as i32);
                                            c.set_decision_notice("".into());
                                            let _ = c.show();
                                            c.invoke_focus_deny();
                                        }
                                    });
                                }
                                BridgeEvent::ConfirmClear { presentation_id } => {
                                    let mut slot = ac_ev.lock().unwrap();
                                    let matches = slot.as_ref().is_some_and(|p| {
                                        p.bridge.as_ref().is_some_and(|(_, pid, _)| *pid == presentation_id)
                                    });
                                    if matches {
                                        *slot = None;
                                    }
                                    drop(slot);
                                    if matches {
                                        let c_c = c_ev.clone();
                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(c) = c_c.upgrade() {
                                                c.invoke_cancel_allow_timer();
                                                let _ = c.hide();
                                            }
                                        });
                                    }
                                }
                                BridgeEvent::Status { state, message } => {
                                    if voice {
                                        let mic_st = map_bridge_status_to_mic_state(&state);
                                        sm_ev.set(mic_st);
                                        if let Some(ref s) = s_ev {
                                            s.set_mic_state(mic_st);
                                        }
                                        let label = match state.as_str() {
                                            "listening" | "ready" | "done" => "Listening",
                                            "muted" => "Off",
                                            "planning" => "Thinking",
                                            "acting" => "Acting",
                                            "confirm" => "Waiting for your confirmation",
                                            "waiting" => "Waiting for you",
                                            "paused" => "Paused",
                                            _ => "Stopped",
                                        };
                                        let w = ui_ev.clone();
                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ui) = w.upgrade() {
                                                ui.set_mic_state(label.into());
                                            }
                                        });
                                    }
                                    let mapped = match state.as_str() {
                                        "listening" => (SurfaceState::Idle, "Listening"),
                                        "ready" => (SurfaceState::Idle, "Ready"),
                                        "muted" => (SurfaceState::Idle, "Mic off"),
                                        "planning" => (SurfaceState::Planning, "Planning"),
                                        "acting" => (SurfaceState::Acting, "Working…"),
                                        "waiting" => (SurfaceState::WaitingForUser, "Waiting for you"),
                                        "confirm" => (SurfaceState::WaitingConfirmation, "Waiting for confirmation"),
                                        "paused" => (SurfaceState::Paused, "Paused"),
                                        "stopped" => (SurfaceState::Stopped, "Stopped"),
                                        "done" => (SurfaceState::Done, "Done"),
                                        _ => (SurfaceState::Acting, "Working…"),
                                    };
                                    let s_c = s_ev.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(ref s) = s_c {
                                            s.set_status(mapped.0, mapped.1, message);
                                        }
                                    });
                                }
                                BridgeEvent::Cursor {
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
                                BridgeEvent::TaskDone { .. } => {}
                            }
                        },
                    );
                    at_bg.store(false, Ordering::Release);
                    crate::overlay::hud_snapshot::set_aries_cursor(None);
                    crate::overlay::hud_snapshot::set_action_highlight(None);
                    let _ = slint::invoke_from_event_loop(move || {
                        if voice && gen_bg.load(Ordering::Acquire) == my_generation {
                            mic_bg.store(false, Ordering::Release);
                            shared_mic_bg.set(super::state::MicState::Off);
                            if let Some(ref s) = s_bg {
                                s.set_mic_state(super::state::MicState::Off);
                            }
                            if let Some(ui) = ui_bg.upgrade() {
                                ui.set_mic_on(false);
                                ui.set_mic_state("Off".into());
                                if let Err(reason) = &res {
                                    ui.set_key_feedback(reason.as_str().into());
                                }
                            }
                        }
                        if let Some(ref s) = s_bg {
                            match res {
                                Ok(msg) => s.set_status(SurfaceState::Done, "Done", msg),
                                Err(msg) if tsf_bg.load(Ordering::Acquire) => {
                                    s.set_status(SurfaceState::Stopped, "Stopped", msg)
                                }
                                Err(msg) => s.set_status(SurfaceState::Failed, "Task failed", msg),
                            }
                        }
                        ref_bg();
                    });
                    return;
                }
                at_bg.store(false, Ordering::Release);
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
                        CommandOutcome::DelegateModel { .. } => {}
                        CommandOutcome::NeedsConfirmation {
                            command_text,
                            action_summary,
                            category,
                            target_app,
                            target_window,
                            target_hwnd,
                        } => {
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
                            *ac_bg.lock().unwrap() = Some(PendingAction {
                                command_text,
                                target_hwnd,
                                target_title: target_window,
                                controller: ctrl.clone(),
                                bridge: None,
                                mcp_reply: None,
                                timer_attested: false,
                            });
                            if let Some(ref s) = s_bg {
                                s.set_status(
                                    SurfaceState::WaitingConfirmation,
                                    "Waiting for confirmation",
                                    "Review the confirmation window (Deny is focused).",
                                );
                            }
                            if let Some(c) = c_bg.upgrade() {
                                c.invoke_cancel_allow_timer();
                                c.set_action_summary(ctrl.action_summary.as_str().into());
                                c.set_target_app(ctrl.target.app.as_str().into());
                                c.set_target_window(ctrl.target.window_title.as_str().into());
                                c.set_category_label(format!("{:?}", ctrl.category).into());
                                c.set_requested_by(ctrl.source_label().into());
                                c.set_remaining_seconds(ctrl.remaining_seconds as i32);
                                c.set_decision_notice("".into());
                                let _ = c.show();
                                c.invoke_focus_deny();
                            }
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
        let disp = dispatch_cmd.clone();
        let tray_ev = tray.clone();
        let surf_h = surface.clone();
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
                    let disp = disp.clone();
                    let tray_ev = tray_ev.clone();
                    let surf_h = surf_h.clone();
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
                        SurfaceEvent::SwitchToAsk => {
                            let _ = store_ask_mode();
                            set_full_mode_indicator(false);
                            let _ = tray_ev.update(QuickPanel::default());
                            if let Some(ui) = ui_w.upgrade() {
                                ui.set_full_mode_active(false);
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
        let hb_timer = std::sync::Arc::clone(&ui_heartbeat);
        confirm.on_allow_timer_triggered(move || {
            hb_timer.beat("on_allow_timer_triggered");
            let outcome = {
                let mut slot = ac.lock().unwrap();
                if let Some(pending) = slot.as_mut() {
                    let current = pending.controller.target.clone();
                    let mut probe = pending.controller.clone();
                    match probe.try_allow_once_with_physical_gate(&current) {
                        Ok(()) => {
                            pending.timer_attested = true;
                            Ok(())
                        }
                        Err(err) => {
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
                pending.timer_attested = false;
            }
        });
    }

    // Confirmation Allow once -> strictly verified by physical_gate (or bound t=0 timer attestation),
    // then dispatches the approved action once!
    let conf_w = confirm.as_weak();
    let ac = active_confirm.clone();
    #[cfg(windows)]
    let disp_conf = dispatch_cmd.clone();
    let hb_allow = std::sync::Arc::clone(&ui_heartbeat);
    confirm.on_allow_once_clicked(move || {
        hb_allow.beat("on_allow_once_clicked");
        enum AllowAction {
            Mcp(u64, u64, Arc<Mutex<Option<tokio::sync::oneshot::Sender<crate::overlay::confirm_pipe::ConfirmPipeReply>>>>),
            Bridge(u64, u64, std::sync::mpsc::Sender<crate::overlay::bridge::BridgeCommand>),
            #[cfg(windows)]
            Dispatch(String, Option<isize>, String),
            #[cfg(not(windows))]
            HideOnly,
            Notice(String),
        }
        let action = {
            let mut slot = ac.lock().unwrap();
            let Some(pending) = slot.as_mut() else {
                return;
            };
            let current = pending.controller.target.clone();
            let attested = pending.timer_attested;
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
            match result {
                Ok(()) => {
                    if let Some((review_id, presentation_id, tx_slot)) = pending.mcp_reply.clone() {
                        *slot = None;
                        AllowAction::Mcp(review_id, presentation_id, tx_slot)
                    } else if let Some((review_id, presentation_id, tx)) = pending.bridge.clone() {
                        *slot = None;
                        AllowAction::Bridge(review_id, presentation_id, tx)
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
            }
        };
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
                if let Some(c) = conf_w.upgrade() {
                    let _ = c.hide();
                }
            }
            AllowAction::Bridge(review_id, presentation_id, tx) => {
                let _ = tx.send(crate::overlay::bridge::BridgeCommand::ConfirmResponse {
                    review_id,
                    presentation_id,
                    allow: true,
                    verified_physical: true,
                });
                if let Some(c) = conf_w.upgrade() {
                    let _ = c.hide();
                }
            }
            #[cfg(windows)]
            AllowAction::Dispatch(cmd, hwnd, title) => {
                if let Some(c) = conf_w.upgrade() {
                    let _ = c.hide();
                }
                disp_conf(cmd, hwnd, title, true, false);
            }
            #[cfg(not(windows))]
            AllowAction::HideOnly => {
                if let Some(c) = conf_w.upgrade() {
                    let _ = c.hide();
                }
            }
            AllowAction::Notice(msg) => {
                if let Some(c) = conf_w.upgrade() {
                    c.set_decision_notice(msg.into());
                }
            }
        }
    });

    let conf_w = confirm.as_weak();
    let ac = active_confirm.clone();
    #[cfg(windows)]
    let surf_deny = surface.clone();
    confirm.on_deny_clicked(move || {
        let was_bridge = {
            let mut slot = ac.lock().unwrap();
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
                } else if let Some((review_id, presentation_id, tx)) = pending.bridge {
                    let _ = tx.send(crate::overlay::bridge::BridgeCommand::ConfirmResponse {
                        review_id,
                        presentation_id,
                        allow: false,
                        verified_physical: false,
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if let Some(c) = conf_w.upgrade() {
            let _ = c.hide();
        }
        #[cfg(windows)]
        if !was_bridge && let Some(ref s) = surf_deny {
            s.set_status(SurfaceState::Stopped, "Denied", "Action was denied.");
        }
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

    // Mic button and Ctrl+Alt+M. Audio leaves the PC only after a physical "Allow".
    #[cfg(windows)]
    {
        let disp_mic = dispatch_cmd.clone();
        let mic = mic_on.clone();
        let gen_mic = mic_generation.clone();
        let tsf_mic = task_stop_flag.clone();
        let shared_mic_cb = shared_mic.clone();
        let surf_mic = surface.clone();
        let mtx_mic = active_model_tx.clone();
        let consent = voice_consent.clone();
        let ui_w = ui.as_weak();
        ui.on_toggle_mic(move || {
            let currently_on = mic.load(Ordering::Acquire);
            let runner_tx = mtx_mic.lock().unwrap().clone();
            match decide_voice_toggle(runner_tx.is_some(), currently_on) {
                VoiceToggleAction::MuteInPlace => {
                    if let Some(tx) = runner_tx {
                        let _ = tx.send(crate::overlay::bridge::BridgeCommand::SetMicEnabled {
                            enabled: false,
                        });
                    }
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
                VoiceToggleAction::ResumeInPlace => {
                    if !consent.load(Ordering::Acquire) {
                        if let Some(ui) = ui_w.upgrade() {
                            ui.set_active_tab(MainTab::Home);
                            ui.set_show_voice_consent(true);
                            let _ = ui.show();
                        }
                        return;
                    }
                    if let Some(tx) = runner_tx {
                        let _ = tx.send(crate::overlay::bridge::BridgeCommand::SetMicEnabled {
                            enabled: true,
                        });
                    }
                    mic.store(true, Ordering::Release);
                    shared_mic_cb.set(super::state::MicState::Listening);
                    if let Some(ref s) = surf_mic {
                        s.set_mic_state(super::state::MicState::Listening);
                    }
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_mic_on(true);
                        ui.set_mic_state("Listening".into());
                    }
                }
                VoiceToggleAction::StartRunner => {
                    // User toggled mic off while the runner was still booting up: cancel startup cleanly.
                    if currently_on {
                        gen_mic.fetch_add(1, Ordering::AcqRel);
                        tsf_mic.store(true, Ordering::Release);
                        mic.store(false, Ordering::Release);
                        shared_mic_cb.set(super::state::MicState::Off);
                        if let Some(ref s) = surf_mic {
                            s.set_mic_state(super::state::MicState::Off);
                            s.set_status(SurfaceState::Idle, "Ready", "");
                        }
                        if let Some(ui) = ui_w.upgrade() {
                            ui.set_mic_on(false);
                            ui.set_mic_state("Off".into());
                        }
                        return;
                    }
                    if consent.load(Ordering::Acquire) {
                        disp_mic(String::new(), None, String::new(), false, true);
                    } else if let Some(ui) = ui_w.upgrade() {
                        ui.set_active_tab(MainTab::Home);
                        ui.set_show_voice_consent(true);
                        let _ = ui.show();
                    }
                }
            }
        });
        let consent = voice_consent.clone();
        let ui_w = ui.as_weak();
        ui.on_allow_voice(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            if !(is_hook_active() && is_recent_physical_input(PHYSICAL_INPUT_WINDOW_MS)) {
                ui.set_key_feedback("Blocked: allowing voice needs a real click or keypress.".into());
                return;
            }
            consent.store(true, Ordering::Release);
            ui.set_show_voice_consent(false);
            ui.invoke_toggle_mic();
        });
    }

    // Global Ctrl+Alt+Space (open centered Pill with caret focused) & Ctrl+Alt+S (stop)!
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
                        PanelAction::TogglePanel => {
                            #[cfg(windows)]
                            if let Some(ref s) = surf_tray {
                                let (hwnd, title) = capture_external_foreground();
                                s.open_from_hotkey(hwnd, title);
                            }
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
                            let _ = tray_for_loop.update(QuickPanel::default());
                            let w = ui_w.clone();
                            #[cfg(windows)]
                            let sw = surf_tray.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_full_mode_active(false);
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
            Ok(n) => format!("Exported {n} memory entry(ies) to {}", export_path.display()),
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

    // Select active provider (persisted in ui_state.json and synced to surface)
    {
        let toml_sel = toml_text.clone();
        let ap_sel = active_provider_id.clone();
        let pr_sel = prefs.clone();
        let pp_sel = prefs_path.clone();
        let ui_w = ui.as_weak();
        #[cfg(windows)]
        let surf_sel = surface.clone();
        ui.on_select_provider(move |provider_id| {
            let id = provider_id.to_string();
            *ap_sel.lock().unwrap() = id.clone();
            {
                let mut p = pr_sel.lock().unwrap();
                p.active_provider = Some(id.clone());
                let _ = p.save_to(&pp_sel);
            }
            let (pname, pmodel, plocal) = provider_meta(&toml_sel, &id);
            let rows = build_provider_rows(&toml_sel, &id);
            if let Some(ui) = ui_w.upgrade() {
                ui.set_active_provider_id(id.as_str().into());
                ui.set_active_provider(pname.as_str().into());
                ui.set_active_model(pmodel.as_str().into());
                ui.set_active_is_local(plocal);
                ui.set_providers(ModelRc::new(VecModel::from(rows)));
                ui.set_key_feedback(format!("Active provider switched to {pname}.").into());
            }
            #[cfg(windows)]
            if let Some(ref s) = surf_sel {
                s.set_model(pmodel, plocal);
            }
        });
    }

    // Save/remove API key in real Windows Credential Manager (off UI thread, dynamic provider!).
    let toml_save = toml_text.clone();
    let ui_w = ui.as_weak();
    let hpr_save = has_provider_ready.clone();
    ui.on_save_provider_key(move |provider, raw_key| {
        let toml_c = toml_save.clone();
        let pid = provider.to_string();
        let raw = raw_key.to_string();
        let w = ui_w.clone();
        let hpr = hpr_save.clone();
        thread::spawn(move || {
            let cred_name = provider_base_url(&toml_c, &pid)
                .and_then(|(_, c)| c)
                .unwrap_or_else(|| format!("{}_API_KEY", pid.to_ascii_uppercase()));
            let store = CredManStore::default();
            let msg = match save_provider_key(&store, &pid, &cred_name, &raw) {
                KeyOpResult::Saved { masked, .. } => format!("Saved for {pid}: {masked}"),
                KeyOpResult::Rejected(r) => r.to_string(),
                KeyOpResult::Failed(e) => e,
                KeyOpResult::Removed { .. } => "Removed".into(),
            };
            let rows = build_provider_rows(&toml_c, &pid);
            let ready = rows.iter().any(|p| p.key_configured || p.is_local);
            hpr.store(ready, Ordering::Release);
            let _ = slint::invoke_from_event_loop(move || {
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
    let hpr_rm = has_provider_ready.clone();
    ui.on_remove_provider_key(move |provider| {
        let toml_c = toml_rm.clone();
        let pid = provider.to_string();
        let w = ui_w.clone();
        let hpr = hpr_rm.clone();
        thread::spawn(move || {
            let cred_name = provider_base_url(&toml_c, &pid)
                .and_then(|(_, c)| c)
                .unwrap_or_else(|| format!("{}_API_KEY", pid.to_ascii_uppercase()));
            let store = CredManStore::default();
            let msg = match remove_provider_key(&store, &pid, &cred_name) {
                KeyOpResult::Removed { .. } => {
                    format!("Removed {pid} key from Credential Manager.")
                }
                KeyOpResult::Failed(e) => e,
                _ => "Done.".into(),
            };
            let rows = build_provider_rows(&toml_c, &pid);
            let ready = rows.iter().any(|p| p.key_configured || p.is_local);
            hpr.store(ready, Ordering::Release);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_key_feedback(msg.into());
                    ui.set_providers(ModelRc::new(VecModel::from(rows)));
                    ui.set_needs_setup(!ready);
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

    // "What interrupts Aries" toggles (saved to ui_state.json, applied live to Pill, aries run & running child).
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let mtx = active_model_tx.clone();
        ui.on_toggle_mouse_pauses(move || {
            let (mouse, keyboard) = {
                let mut p = pr.lock().unwrap();
                p.mouse_pauses = !p.mouse_pauses;
                let _ = p.save_to(&pp);
                (p.mouse_pauses, p.keyboard_pauses)
            };
            crate::control::physical_gate::set_pause_settings(mouse, keyboard);
            if let Some(tx) = mtx.lock().unwrap().as_ref() {
                let _ = tx.send(crate::overlay::bridge::BridgeCommand::InterruptSettings {
                    mouse_pauses: mouse,
                    keyboard_pauses: keyboard,
                });
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_mouse_pauses(mouse);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let mtx = active_model_tx.clone();
        ui.on_toggle_keyboard_pauses(move || {
            let (mouse, keyboard) = {
                let mut p = pr.lock().unwrap();
                p.keyboard_pauses = !p.keyboard_pauses;
                let _ = p.save_to(&pp);
                (p.mouse_pauses, p.keyboard_pauses)
            };
            crate::control::physical_gate::set_pause_settings(mouse, keyboard);
            if let Some(tx) = mtx.lock().unwrap().as_ref() {
                let _ = tx.send(crate::overlay::bridge::BridgeCommand::InterruptSettings {
                    mouse_pauses: mouse,
                    keyboard_pauses: keyboard,
                });
            }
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
    ui.on_switch_to_ask(move || {
        let _ = store_ask_mode();
        set_full_mode_indicator(false);
        let _ = tray_ask.update(QuickPanel::default());
        if let Some(ui) = ui_w.upgrade() {
            ui.set_full_mode_active(false);
            ui.set_key_feedback("Switched back to Ask mode.".into());
        }
        #[cfg(windows)]
        if let Some(ref s) = surf_ask {
            s.set_full(false);
        }
    });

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
        ui.on_toggle_action_timer(move || {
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
        ui.on_toggle_remembers_conversation(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                p.remembers_conversation = !p.remembers_conversation;
                let _ = p.save_to(&pp);
                p.remembers_conversation
            };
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
        match authorize_full_mode_from_ui(true, true)
            .and_then(|token| store_full_mode_consent(&token))
        {
            Ok(()) => {
                set_full_mode_indicator(true);
                let _ = tray_full.update(QuickPanel::default());
                if let Some(ui) = ui_w.upgrade() {
                    ui.set_full_mode_active(true);
                    ui.set_key_feedback(
                        "Full mode enabled. Press Ctrl+Alt+S or Esc to stop at any time."
                            .into(),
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
        }
    });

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
        ui.on_toggle_live_mode(move |on| {
            let local_only = {
                let mut p = pr.lock().unwrap();
                if on && (p.voice_stays_local || !p.local_stt_model.is_empty()) {
                    false
                } else {
                    p.live_mode = on;
                    let _ = p.save_to(&pp);
                    p.live_mode
                }
            };
            if let Some(u) = ui_w.upgrade() {
                if on && !local_only {
                    u.set_live_mode(false);
                    u.set_stt_feedback(
                        "Live mode stays off while local-only speech to text is enabled.".into(),
                    );
                } else if u.get_mic_on() != on {
                    u.invoke_toggle_mic();
                }
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_execution_style(move |style| {
            let s = style.to_string();
            let allowed = if s == "drive" {
                load_authorized_mode() == PermissionMode::Full
            } else {
                true
            };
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
            if let Some(u) = ui_w.upgrade() {
                u.set_execution_style(s.into());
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
                    if ok { "Copied answer." } else { "Could not copy." }.into(),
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
                .map(|r| format!("{}\t{}\t{}\t{} ms", r.time, r.request, r.outcome, r.latency_ms))
                .collect::<Vec<_>>()
                .join("\n");
            let ok = copy_text_to_clipboard(text);
            if let Some(u) = ui_w.upgrade() {
                u.set_diagnostic_feedback(
                    if ok { "Copied history log." } else { "Could not copy log." }.into(),
                );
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
                    p.active_provider.as_deref().unwrap_or("gemini"),
                    !p.custom_endpoint.trim().is_empty(),
                    p.decider_provider,
                    p.decider_model,
                    p.execution_style,
                    p.voice_stays_local,
                    if p.local_stt_model.is_empty() { "cloud" } else { &p.local_stt_model },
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
                let _ = std::process::Command::new("explorer.exe").arg(&dd).spawn();
            }
        });
    }
    {
        let sf = stop_flag.clone();
        #[cfg(windows)]
        let surf_q = surface.clone();
        ui.on_quit_app(move || {
            sf.store(true, Ordering::Relaxed);
            #[cfg(windows)]
            if let Some(ref s) = surf_q {
                s.quit();
            }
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
                .map(|d| (d.name.to_string(), d.default_model.to_string(), d.base_url.to_string()))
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
                    u.set_custom_endpoint_feedback("Endpoint URL must start with http:// or https://".into());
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

    // ChatGPT / Codex CLI login plan (optional legacy fallback)
    let siwc_auth = Arc::new(crate::models::siwc_auth::SiwcAuthManager::production());
    {
        let summary = siwc_auth.account_summary();
        ui.set_siwc_connected(summary.connected);
        ui.set_siwc_account_label(summary.label.into());
        ui.set_siwc_selected_model(summary.selected_model_slug.into());
        if summary.connected {
            ui.set_siwc_is_error(false);
            ui.set_siwc_status_text("Signed in via OpenAI (store: false, stream: true).".into());
            // Populate live account model list off the UI thread (zero blocking).
            let auth_m = siwc_auth.clone();
            let ui_w = ui.as_weak();
            thread::spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                    return;
                };
                let client = crate::models::brain::siwc_responses::SiwcResponsesClient::production(auth_m);
                let res = rt.block_on(client.list_models());
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = ui_w.upgrade() {
                        match res {
                            Ok(models) => {
                                crate::models::siwc_auth::trace_siwc(&format!(
                                    "startup_models_loaded={}",
                                    models.len()
                                ));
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
                                        "Connected, but OpenAI returned 0 listable models. Click Refresh models.".into(),
                                    );
                                }
                                u.set_siwc_models(ModelRc::new(VecModel::from(rows)));
                            }
                            Err(e) => {
                                crate::models::siwc_auth::trace_siwc("startup_models_err");
                                u.set_siwc_is_error(true);
                                u.set_siwc_status_text(
                                    format!("Signed in, but could not load models: {e}").into(),
                                );
                            }
                        }
                    }
                });
            });
        }
    }
    {
        let auth_in = siwc_auth.clone();
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ap = active_provider_id.clone();
        let toml_siwc = toml_text.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_sign_in(move || {
            let auth_t = auth_in.clone();
            let pr_t = pr.clone();
            let pp_t = pp.clone();
            let ap_t = ap.clone();
            let toml_t = toml_siwc.clone();
            let w = ui_w.clone();
            let existing_id = {
                let s = auth_in.account_summary();
                (!s.account_id.is_empty()).then_some(s.account_id)
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_busy(true);
                u.set_siwc_is_error(false);
                u.set_siwc_status_text("Opening OpenAI sign-in in your browser…".into());
            }
            thread::spawn(move || {
                crate::models::siwc_auth::trace_siwc("start_sign_in");
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                    return;
                };
                let res = rt.block_on(async {
                    let (listener, pending, auth_url) =
                        auth_t.start_sign_in(existing_id.as_deref()).await?;
                    // Never log `auth_url` (may contain `id_token_hint`).
                    open_url_in_default_browser(&auth_url).map_err(|e| {
                        crate::models::siwc_auth::trace_siwc("browser_launch_err");
                        let copied = copy_utf8_to_clipboard(&auth_url);
                        let hint = if copied {
                            " Sign-in link copied to your clipboard — paste it into your browser to continue."
                        } else {
                            ""
                        };
                        crate::models::siwc_auth::SiwcError::Callback(format!(
                            "Could not open your browser ({e}).{hint}"
                        ))
                    })?;
                    crate::models::siwc_auth::trace_siwc("browser_opened");
                    let w_opened = w.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(u) = w_opened.upgrade() {
                            u.set_siwc_is_error(false);
                            u.set_siwc_status_text(
                                "Browser opened — complete sign-in on OpenAI's page, then return here."
                                    .into(),
                            );
                        }
                    });
                    let summary = auth_t
                        .complete_sign_in(listener, &pending, Duration::from_secs(300))
                        .await?;
                    let client = crate::models::brain::siwc_responses::SiwcResponsesClient::production(
                        auth_t.clone(),
                    );
                    let models_res = client.list_models().await.map_err(|e| e.to_string());
                    match &models_res {
                        Ok(list) => crate::models::siwc_auth::trace_siwc(&format!(
                            "models_loaded={}",
                            list.len()
                        )),
                        Err(_) => crate::models::siwc_auth::trace_siwc("models_load_err"),
                    }
                    Ok::<_, crate::models::siwc_auth::SiwcError>((summary, models_res))
                });
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_siwc_busy(false);
                        match res {
                            Ok((summary, models_res)) => {
                                u.set_siwc_connected(summary.connected);
                                u.set_siwc_account_label(summary.label.into());
                                match models_res {
                                    Ok(models) => {
                                        let rows: Vec<crate::ui::SiwcModelRow> = models
                                            .into_iter()
                                            .map(|m| crate::ui::SiwcModelRow {
                                                slug: m.slug.into(),
                                                display_name: m.display_name.into(),
                                            })
                                            .collect();
                                        let current = u.get_siwc_selected_model().to_string();
                                        let picked = rows
                                            .iter()
                                            .find(|r| r.slug.as_str() == current)
                                            .or_else(|| rows.first())
                                            .map(|r| r.slug.to_string());
                                        if let Some(slug) = picked {
                                            u.set_siwc_selected_model(slug.clone().into());
                                            let _ = auth_t.save_selected_model(&slug);
                                            *ap_t.lock().unwrap() = "chatgpt_siwc".into();
                                            {
                                                let mut p = pr_t.lock().unwrap();
                                                p.active_provider = Some("chatgpt_siwc".into());
                                                let _ = p.save_to(&pp_t);
                                            }
                                            u.set_active_provider_id("chatgpt_siwc".into());
                                            u.set_active_provider("ChatGPT Plan (SIWC)".into());
                                            u.set_active_model(slug.clone().into());
                                            u.set_active_is_local(false);
                                            u.set_providers(ModelRc::new(VecModel::from(
                                                build_provider_rows(&toml_t, "chatgpt_siwc"),
                                            )));
                                            u.set_siwc_is_error(false);
                                            u.set_siwc_status_text(
                                                format!(
                                                    "Connected — {} model(s) loaded; active: {slug}.",
                                                    rows.len()
                                                )
                                                .into(),
                                            );
                                        } else {
                                            u.set_siwc_is_error(true);
                                            u.set_siwc_status_text(
                                                "Connected, but OpenAI returned 0 listable models. Click Refresh models."
                                                    .into(),
                                            );
                                        }
                                        u.set_siwc_models(ModelRc::new(VecModel::from(rows)));
                                    }
                                    Err(err) => {
                                        u.set_siwc_is_error(true);
                                        u.set_siwc_status_text(
                                            format!(
                                                "Signed in, but could not load models: {err}. Click Refresh models to retry."
                                            )
                                            .into(),
                                        );
                                    }
                                }
                            }
                            Err(e) => {
                                crate::models::siwc_auth::trace_siwc(&format!(
                                    "sign_in_err={}",
                                    e
                                        .to_string()
                                        .chars()
                                        .take(120)
                                        .collect::<String>()
                                ));
                                u.set_siwc_is_error(true);
                                u.set_siwc_status_text(e.to_string().into());
                            }
                        }
                    }
                });
            });
        });
    }
    {
        let auth_out = siwc_auth.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_sign_out(move || {
            let auth_t = auth_out.clone();
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_busy(true);
            }
            thread::spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                    return;
                };
                let res = rt.block_on(auth_t.sign_out());
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_siwc_busy(false);
                        u.set_siwc_connected(false);
                        u.set_siwc_models(ModelRc::new(VecModel::from(Vec::<crate::ui::SiwcModelRow>::new())));
                        match res {
                            Ok(true) => u.set_siwc_status_text("Signed out and revoked remotely.".into()),
                            Ok(false) => u.set_siwc_status_text(
                                "Signed out locally (remote revocation could not be confirmed; disconnect in ChatGPT Settings if needed).".into(),
                            ),
                            Err(e) => u.set_siwc_status_text(e.to_string().into()),
                        }
                    }
                });
            });
        });
    }
    {
        let auth_ref = siwc_auth.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_refresh_models(move || {
            let auth_t = auth_ref.clone();
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_busy(true);
            }
            thread::spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                    return;
                };
                let client = crate::models::brain::siwc_responses::SiwcResponsesClient::production(auth_t);
                let res = rt.block_on(client.list_models());
                let _ = slint::invoke_from_event_loop(move || {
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
                                        "OpenAI returned 0 listable models for this account.".into()
                                    } else {
                                        format!("Loaded {} models from your ChatGPT plan.", rows.len())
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
                    }
                });
            });
        });
    }
    {
        let auth_sel = siwc_auth;
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_siwc_select_model(move |slug| {
            let s = slug.to_string();
            let _ = auth_sel.save_selected_model(&s);
            {
                let mut p = pr.lock().unwrap();
                p.active_provider = Some("chatgpt_siwc".into());
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_siwc_selected_model(s.clone().into());
                u.set_active_provider_id("chatgpt_siwc".into());
                u.set_active_provider("ChatGPT Plan (SIWC)".into());
                u.set_active_model(s.into());
                u.set_siwc_status_text("Model selected and set as active provider.".into());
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

    // ChatGPT / Codex CLI login plan
    {
        let ui_w = ui.as_weak();
        ui.on_check_codex_plan(move || {
            let w = ui_w.clone();
            thread::spawn(move || {
                let status = crate::ui::codex_plan::check_codex_status();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_codex_usable(status.usable());
                        u.set_codex_can_sign_in(status.can_sign_in());
                        u.set_codex_status_text(status.summary().into());
                    }
                });
            });
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_sign_in_codex(move || {
            let msg = match crate::ui::codex_plan::launch_codex_login() {
                Ok(m) => m,
                Err(e) => e,
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_codex_status_text(msg.into());
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_toggle_use_chatgpt_plan(move |on| {
            {
                let mut p = pr.lock().unwrap();
                p.use_chatgpt_plan = on;
                if on {
                    p.active_provider = Some("chatgpt".into());
                }
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade()
                && on
            {
                u.set_active_provider("ChatGPT Plan (Codex CLI)".into());
                u.set_active_model(crate::ui::codex_plan::DEFAULT_CHATGPT_MODEL.into());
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
        ui.on_set_confirm_countdown(move |secs| {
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
                u.set_shortcut_feedback("Hotkeys saved (restart Aries if global registration changes).".into());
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
    let stt_cancel = Arc::new(AtomicBool::new(false));
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_set_voice_stays_local(move |on| {
            {
                let mut p = pr.lock().unwrap();
                p.voice_stays_local = on;
                if on {
                    p.live_mode = false;
                }
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade()
                && on
            {
                u.set_live_mode(false);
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
        const LANGS: &[&str] = &["Auto", "en", "es", "fr", "de", "pt", "hi", "ar", "zh", "ja", "ko", "ru"];
        ui.on_cycle_voice_language(move || {
            let next = {
                let mut p = pr.lock().unwrap();
                let cur = if p.voice_language.is_empty() { "Auto" } else { p.voice_language.as_str() };
                let idx = LANGS.iter().position(|l| *l == cur).unwrap_or(0);
                let val = LANGS[(idx + 1) % LANGS.len()];
                p.voice_language = if val == "Auto" { String::new() } else { val.into() };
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
                let msg = if engine == "openai" {
                    play_openai_tts_test(rate_pct)
                } else {
                    play_windows_tts_test(rate_pct)
                };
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
        let ui_w = ui.as_weak();
        ui.on_download_stt_model(move |id| {
            let id_s = id.to_string();
            cancel_dl.store(false, Ordering::Release);
            let cancel_t = cancel_dl.clone();
            let pr_t = pr.clone();
            let pp_t = pp.clone();
            let w = ui_w.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_stt_feedback(format!("Starting download for {id_s}…").into());
            }
            thread::spawn(move || {
                let id_for_cb = id_s.clone();
                let w_prog = w.clone();
                let res = crate::ui::stt_models::download_model_blocking(
                    &id_s,
                    cancel_t,
                    move |pct| {
                        let id_p = id_for_cb.clone();
                        let w_p = w_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w_p.upgrade() {
                                u.set_local_stt_models(ModelRc::new(VecModel::from(
                                    build_local_stt_rows("", Some((&id_p, pct))),
                                )));
                            }
                        });
                    },
                );
                let active_after = match &res {
                    Ok(_) => {
                        let mut p = pr_t.lock().unwrap();
                        p.local_stt_model = id_s.clone();
                        p.voice_stays_local = true;
                        p.live_mode = false;
                        let _ = p.save_to(&pp_t);
                        id_s.clone()
                    }
                    Err(_) => pr_t.lock().unwrap().local_stt_model.clone(),
                };
                let msg = match res {
                    Ok(path) => format!("Downloaded to {}", path.display()),
                    Err(e) => format!("Download stopped: {e}"),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        u.set_stt_feedback(msg.into());
                        u.set_local_stt_models(ModelRc::new(VecModel::from(
                            build_local_stt_rows(&active_after, None),
                        )));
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
        let ui_w = ui.as_weak();
        ui.on_use_stt_model(move |id| {
            let id_s = id.to_string();
            {
                let mut p = pr.lock().unwrap();
                p.local_stt_model = id_s.clone();
                p.voice_stays_local = !id_s.is_empty();
                let _ = p.save_to(&pp);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_voice_stays_local(!id_s.is_empty());
                u.set_stt_feedback(format!("Selected local STT model: {id_s}").into());
                u.set_local_stt_models(ModelRc::new(VecModel::from(
                    build_local_stt_rows(&id_s, None),
                )));
            }
        });
    }
    {
        let pr = prefs.clone();
        let pp = prefs_path.clone();
        let ui_w = ui.as_weak();
        ui.on_remove_stt_model(move |id| {
            let id_s = id.to_string();
            let msg = match crate::ui::stt_models::remove_model(&id_s) {
                Ok(()) => {
                    let mut p = pr.lock().unwrap();
                    if p.local_stt_model == id_s {
                        p.local_stt_model.clear();
                        let _ = p.save_to(&pp);
                    }
                    format!("Removed {id_s}.")
                }
                Err(e) => e,
            };
            let active_id = pr.lock().unwrap().local_stt_model.clone();
            if let Some(u) = ui_w.upgrade() {
                u.set_stt_feedback(msg.into());
                u.set_local_stt_models(ModelRc::new(VecModel::from(
                    build_local_stt_rows(&active_id, None),
                )));
            }
        });
    }
    {
        let pr = prefs.clone();
        let ui_w = ui.as_weak();
        ui.on_scan_stt_models(move || {
            let active_id = pr.lock().unwrap().local_stt_model.clone();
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
                        u.set_local_stt_models(ModelRc::new(VecModel::from(
                            build_local_stt_rows(&active_id, None),
                        )));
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
    if let Some(ref s) = surface {
        s.quit();
    }
    #[cfg(windows)]
    drop(ui_instance_guard);
    Ok(())
}

/// Ask the bridged child runner to stop and exit cleanly (releasing held inputs),
/// waiting up to 2 s before falling back to `kill()`.
fn stop_model_child_gracefully(
    child_slot: &Arc<Mutex<Option<std::process::Child>>>,
    tx_slot: &Arc<Mutex<Option<std::sync::mpsc::Sender<crate::overlay::bridge::BridgeCommand>>>>,
) {
    if let Some(tx) = tx_slot.lock().unwrap().take() {
        let _ = tx.send(crate::overlay::bridge::BridgeCommand::Stop);
        let _ = tx.send(crate::overlay::bridge::BridgeCommand::Quit);
    }
    if let Some(mut child) = child_slot.lock().unwrap().take() {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if std::time::Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(40));
                }
                _ => {
                    let _ = child.kill();
                    let kill_deadline = std::time::Instant::now() + Duration::from_secs(1);
                    while std::time::Instant::now() < kill_deadline {
                        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(25));
                    }
                    return;
                }
            }
        }
    }
}

/// Delegate a non-instant Pill request to the real Aries model loop (`aries run --text-only --headless`)
/// with the stdio UI bridge enabled so confirmations (`ConfirmPromptWindow`), Stop, takeover pause,
/// and the Aries cursor all reach the child process. Credentials pass strictly in memory (never logged/TOML).
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run_model_task_from_pill(
    prompt: &str,
    voice: bool,
    provider_id: &str,
    toml_text: &str,
    custom_instructions: &str,
    silence_duration_ms: u64,
    data_dir: &std::path::Path,
    stop_flag: &Arc<AtomicBool>,
    child_slot: &Arc<Mutex<Option<std::process::Child>>>,
    tx_slot: &Arc<Mutex<Option<std::sync::mpsc::Sender<crate::overlay::bridge::BridgeCommand>>>>,
    on_event: impl Fn(crate::overlay::bridge::BridgeEvent) + Send + 'static,
) -> Result<String, String> {
    use crate::overlay::bridge::{BridgeCommand, BridgeEvent, PARENT_PID_ENV, UI_BRIDGE_ENV, parse_event_line};
    use std::io::{BufRead, BufReader, Write};

    let val = toml::from_str::<toml::Value>(toml_text)
        .map_err(|_| "Could not parse config/models.toml.".to_string())?;
    let entry = val
        .get("providers")
        .and_then(|p| p.get(provider_id))
        .ok_or_else(|| format!("Provider '{provider_id}' not found in config/models.toml."))?;
    let adapter = entry
        .get("adapter")
        .and_then(|v| v.as_str())
        .unwrap_or("gemini-live");
    let model = entry
        .get("default_model")
        .and_then(|v| v.as_str())
        .unwrap_or("gemini-live-1");
    let env_name = entry
        .get("api_key_env")
        .and_then(|v| v.as_str())
        .unwrap_or("GEMINI_API_KEY");
    let cred_name = entry
        .get("credential_name")
        .and_then(|v| v.as_str())
        .unwrap_or(env_name);

    let full_prompt = if custom_instructions.trim().is_empty() {
        prompt.to_string()
    } else {
        format!(
            "User preferences: {}\n\nRequest: {prompt}",
            custom_instructions.trim()
        )
    };

    let cfg_path = data_dir.join("pill_runtime.toml");
    let cfg_toml = runner_config(adapter, model, env_name, voice);
    let _ = std::fs::create_dir_all(data_dir);
    std::fs::write(&cfg_path, cfg_toml).map_err(|e| format!("Could not write runtime config: {e}"))?;

    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate aries.exe: {e}"))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("run");
    if !voice {
        cmd.arg("--text-only");
    }
    cmd.args(["--headless", "--config"]).arg(&cfg_path);
    if !voice {
        cmd.args(["--prompt", &full_prompt]);
    }
    cmd.env(UI_BRIDGE_ENV, "1")
        .env(PARENT_PID_ENV, std::process::id().to_string())
        .env(
            "ARIES_SILENCE_DURATION_MS",
            silence_duration_ms.clamp(100, 5_000).to_string(),
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    // Inject API key from Windows Credential Manager strictly in memory if saved.
    let store = CredManStore::default();
    if let Ok(Some(secret)) = store.lookup(cred_name) {
        cmd.env(env_name, secret.expose());
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start Aries model runner: {e}"))?;

    let child_stdin = child.stdin.take();
    let child_stdout = child.stdout.take();
    let child_stderr = child.stderr.take();
    let stderr_tail: Arc<Mutex<std::collections::VecDeque<String>>> =
        Arc::new(Mutex::new(std::collections::VecDeque::with_capacity(8)));
    if let Some(stderr) = child_stderr {
        let tail = stderr_tail.clone();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let mut g = tail.lock().unwrap_or_else(|e| e.into_inner());
                if g.len() >= 8 {
                    g.pop_front();
                }
                g.push_back(trimmed.to_owned());
            }
        });
    }
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<BridgeCommand>();
    *tx_slot.lock().unwrap() = Some(cmd_tx.clone());
    *child_slot.lock().unwrap() = Some(child);

    if let Some(mut stdin) = child_stdin {
        thread::spawn(move || {
            for msg in cmd_rx {
                if let Ok(json) = serde_json::to_string(&msg)
                    && (writeln!(stdin, "{json}").is_err() || stdin.flush().is_err())
                {
                    break;
                }
                if matches!(msg, BridgeCommand::Quit) {
                    break;
                }
            }
        });
    }

    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<BridgeEvent>();
    if let Some(stdout) = child_stdout {
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(ev) = parse_event_line(&line)
                    && ev_tx.send(ev).is_err()
                {
                    break;
                }
            }
        });
    }

    let mut final_result: Option<Result<String, String>> = None;
    loop {
        while let Ok(ev) = ev_rx.try_recv() {
            if let BridgeEvent::TaskDone { ok, message } = &ev {
                final_result = Some(if *ok {
                    Ok(format!("{message} ({model})"))
                } else {
                    Err(message.clone())
                });
                let _ = cmd_tx.send(BridgeCommand::Quit);
            }
            on_event(ev);
        }
        if stop_flag.load(Ordering::Acquire) {
            stop_model_child_gracefully(child_slot, tx_slot);
            return Err("Cancelled immediately.".into());
        }
        if let Some(res) = final_result.take() {
            let _ = cmd_tx.send(BridgeCommand::Quit);
            stop_model_child_gracefully(child_slot, tx_slot);
            return res;
        }
        let finished = {
            let mut guard = child_slot.lock().unwrap();
            match guard.as_mut() {
                Some(c) => match c.try_wait() {
                    Ok(Some(status)) => {
                        guard.take();
                        Some(status.success())
                    }
                    Ok(None) => None,
                    Err(_) => {
                        guard.take();
                        Some(false)
                    }
                },
                None => {
                    *tx_slot.lock().unwrap() = None;
                    return Err("Cancelled.".into());
                }
            }
        };
        if let Some(ok) = finished {
            *tx_slot.lock().unwrap() = None;
            return if ok {
                Ok(format!("Completed with {model}."))
            } else {
                let detail = stderr_tail
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .back()
                    .cloned();
                Err(match detail {
                    Some(line) => format!("Voice/model runner failed: {line}"),
                    None => "Model task exited before finishing. Check Activity log.".into(),
                })
            };
        }
        thread::sleep(Duration::from_millis(40));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceToggleAction {
    MuteInPlace,
    ResumeInPlace,
    StartRunner,
}

/// Keeps the single long-lived voice/text runner process alive across mic toggles.
pub(crate) fn decide_voice_toggle(runner_alive: bool, currently_on: bool) -> VoiceToggleAction {
    match (runner_alive, currently_on) {
        (true, true) => VoiceToggleAction::MuteInPlace,
        (true, false) => VoiceToggleAction::ResumeInPlace,
        (false, _) => VoiceToggleAction::StartRunner,
    }
}

pub(crate) fn map_bridge_status_to_mic_state(state: &str) -> super::state::MicState {
    match state {
        "listening" | "ready" => super::state::MicState::Listening,
        "muted" => super::state::MicState::Off,
        "planning" => super::state::MicState::Thinking,
        "confirm" | "waiting" => super::state::MicState::Asking,
        "done" => super::state::MicState::Done,
        "acting" => super::state::MicState::Thinking,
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
    if url.is_empty() || url.contains('\0') {
        return Err("invalid URL".into());
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("unsupported URL scheme".into());
    }
    Ok(())
}

fn copy_utf8_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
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

fn play_openai_tts_test(rate_pct: i32) -> String {
    let store = CredManStore::default();
    let secret = std::env::var("OPENAI_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(crate::config::credentials::SecretValue::new)
        .or_else(|| store.lookup("OPENAI_API_KEY").ok().flatten());
    let Some(secret) = secret.filter(|s| !s.expose().trim().is_empty()) else {
        return "No OpenAI API key saved yet. Add OPENAI_API_KEY under Models → API Keys, or switch to On this PC."
            .into();
    };
    let (_, speed) = tts_rate_from_pct(rate_pct);
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return "Could not start HTTP runtime for OpenAI speech test.".into();
    };
    let bytes_res = rt.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;
        let resp = client
            .post("https://api.openai.com/v1/audio/speech")
            .bearer_auth(secret.expose().trim())
            .json(&serde_json::json!({
                "model": "gpt-4o-mini-tts",
                "voice": "alloy",
                "input": "Aries OpenAI speech output is working.",
                "response_format": "wav",
                "speed": speed,
            }))
            .send()
            .await
            .map_err(|e| format!("Network error reaching OpenAI TTS: {e}"))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let detail = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(str::to_string))
                .unwrap_or_else(|| body.chars().take(160).collect());
            return Err(format!("OpenAI TTS returned HTTP {}: {detail}", status.as_u16()));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("Failed reading OpenAI audio stream: {e}"))
    });
    let wav_bytes = match bytes_res {
        Ok(b) if !b.is_empty() => b,
        Ok(_) => return "OpenAI TTS returned an empty audio file.".into(),
        Err(msg) => return msg,
    };

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        let tmp = std::env::temp_dir().join(format!(
            "aries-tts-test-{}.wav",
            std::process::id()
        ));
        if let Err(e) = std::fs::write(&tmp, &wav_bytes) {
            return format!("Could not write temporary WAV file: {e}");
        }
        let escaped = tmp.to_string_lossy().replace('\'', "''");
        let script = format!(
            "try {{ $p = New-Object System.Media.SoundPlayer('{escaped}'); $p.PlaySync(); $p.Dispose() }} \
             catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}"
        );
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(0x0800_0000)
            .output();
        let _ = std::fs::remove_file(&tmp);
        match out {
            Ok(o) if o.status.success() => "Played OpenAI test reply (gpt-4o-mini-tts).".into(),
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let short: String = if err.is_empty() {
                    format!("exit code {:?}", o.status.code())
                } else {
                    err.chars().take(180).collect()
                };
                format!("OpenAI audio downloaded, but playback failed: {short}")
            }
            Err(e) => format!("OpenAI audio downloaded, but could not launch player: {e}"),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = wav_bytes;
        "OpenAI TTS playback test is only available on Windows.".into()
    }
}

#[cfg(windows)]
struct UiInstanceGuard {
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
    fn voice_runner_keeps_duplex_speech_on_without_a_wake_word() {
        for (voice, speech) in [(true, "passthrough"), (false, "disabled")] {
            let toml = runner_config("gemini-live", "gemini-live-1", "GEMINI_API_KEY", voice);
            let app = crate::config::AppConfig::from_toml_str(&toml).unwrap();
            assert_eq!(app.routing.speech.provider(), speech);
            assert!(!crate::control::ControlConfig::from(&app).wake_enabled);
        }
    }

    #[test]
    fn provider_lookup_reads_real_models_toml() {
        let toml_text = include_str!("../../config/models.toml");
        let (url, cred) = provider_base_url(toml_text, "gemini").expect("gemini entry");
        assert!(url.starts_with("https://"));
        assert_eq!(cred.as_deref(), Some("GEMINI_API_KEY"));
    }

    #[test]
    fn voice_toggle_keeps_single_runner_alive_and_maps_mic_states() {
        use crate::ui::state::MicState;
        assert_eq!(
            decide_voice_toggle(false, false),
            VoiceToggleAction::StartRunner
        );
        assert_eq!(
            decide_voice_toggle(true, true),
            VoiceToggleAction::MuteInPlace
        );
        assert_eq!(
            decide_voice_toggle(true, false),
            VoiceToggleAction::ResumeInPlace
        );
        assert_eq!(
            map_bridge_status_to_mic_state("listening"),
            MicState::Listening
        );
        assert_eq!(
            map_bridge_status_to_mic_state("planning"),
            MicState::Thinking
        );
        assert_eq!(
            map_bridge_status_to_mic_state("confirm"),
            MicState::Asking
        );
        assert_eq!(
            map_bridge_status_to_mic_state("done"),
            MicState::Done
        );
        assert_eq!(
            map_bridge_status_to_mic_state("stopped"),
            MicState::Off
        );
        assert_eq!(
            map_bridge_status_to_mic_state("muted"),
            MicState::Off
        );
    }
}
