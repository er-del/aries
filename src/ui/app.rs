//! Real desktop UI launcher for `aries.exe` (`Command::Ui`).
//! Wires together:
//! - Slint `MainWindow` (real `config/models.toml`, real `CredManStore`, real `action_log-*.jsonl`, real `ui_memory.json`)
//! - Dedicated hidden-at-startup `AriesSurfaceWindow` (Orb/Pill/Panel) opened on `Ctrl+Alt+Space`
//! - Real `ConfirmPromptWindow` connected to `physical_gate` (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`)
//! - First-run `SetupWizardWindow` auto-launched when setup hasn't completed or been skipped
//! - Real Win32 system tray (`platform_tray()`) with Aries icon & `Switch to Ask` (never `Switch to Full`)
//! - Authenticated `test_provider_key_live` probe (off UI thread, checks real API key!)
//! - Settings mode switch strictly enforcing real physical input via `physical_gate`

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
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
    control::{
        Action, Update,
        permission::{
            ActionSource, GateDecision, PermissionMode,
            authorize_full_mode_from_ui, evaluate_permission_gate, load_authorized_mode,
            store_ask_mode, store_full_mode_consent,
        },
        physical_gate::{PHYSICAL_INPUT_WINDOW_MS, is_hook_active, is_recent_physical_input},
    },
    overlay::{PanelAction, hud_snapshot::set_full_mode_indicator, panel::QuickPanel},
    tray::platform_tray,
};

use super::{
    AriesSurfaceWindow, ConfirmPromptWindow, DEFAULT_COMMAND_BAR_HOTKEY, MainTab, MainWindow,
    SetupWizardWindow, SurfaceForm, SurfaceState,
    confirm::{ConfirmationController, TargetFingerprint},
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

/// Install lightweight Win32 `WH_KEYBOARD_LL` + `WH_MOUSE_LL` hooks so
/// `control::physical_gate` can attest real physical vs injected input.
#[cfg(windows)]
fn start_physical_input_hooks(stop_flag: Arc<AtomicBool>) -> bool {
    use std::sync::mpsc;
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED,
            LLKHF_UP, LLMHF_INJECTED, LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT, PM_REMOVE,
            PeekMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
            WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
        },
    };

    unsafe extern "system" fn kb_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let ev = unsafe { &*(lp as *const KBDLLHOOKSTRUCT) };
            let pressed = ev.flags & LLKHF_UP == 0;
            let injected = ev.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0;
            if pressed {
                if injected {
                    crate::control::physical_gate::record_injected_event();
                } else {
                    crate::control::physical_gate::record_physical_press();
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
                thread::sleep(Duration::from_millis(20));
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

/// Launch the real Aries desktop app (`MainWindow`, hidden `AriesSurfaceWindow`,
/// `ConfirmPromptWindow`, first-run `SetupWizardWindow`, tray, global hotkey, and physical-input hooks).
pub fn launch_desktop_ui() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let prefs_path = UiPreferences::default_path();
    let prefs = Rc::new(RefCell::new(UiPreferences::load_from(&prefs_path)));
    let data_dir = prefs_path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    // Apply persisted hosted-screenshot consent immediately before any model call.
    set_hosted_screenshot_consent(prefs.borrow().hosted_screenshot_consent);

    let initial_full = load_authorized_mode() == PermissionMode::Full;
    set_full_mode_indicator(initial_full);

    let stop_flag = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let hooks_live = start_physical_input_hooks(stop_flag.clone());
    #[cfg(not(windows))]
    let hooks_live = false;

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

    let memory_path = MemoryViewModel::default_store_path();
    let memory_vm = Rc::new(RefCell::new(MemoryViewModel::load_from_file(&memory_path)));

    let hotkey_label = prefs
        .borrow()
        .command_bar_hotkey
        .clone()
        .unwrap_or_else(|| DEFAULT_COMMAND_BAR_HOTKEY.into());

    // Main window
    let ui = MainWindow::new()?;
    ui.set_dark_mode(prefs.borrow().dark_mode_override.unwrap_or(false));
    ui.set_high_contrast(prefs.borrow().high_contrast);
    ui.set_reduce_motion(prefs.borrow().reduce_motion);
    ui.set_full_mode_active(initial_full);
    ui.set_active_tab(MainTab::Home);
    ui.set_bar_hotkey(hotkey_label.as_str().into());
    ui.set_data_dir(data_dir.display().to_string().into());
    ui.set_skipped_log_lines(skipped as i32);
    ui.set_needs_setup(!providers.iter().any(|p| p.key_configured || p.is_local));
    ui.set_providers(ModelRc::new(VecModel::from(providers)));
    ui.set_activity_rows(ModelRc::new(VecModel::from(activity)));
    ui.set_memory_rows(ModelRc::new(VecModel::from(memory_vm.borrow().visible_rows())));
    if !hooks_live {
        ui.set_key_feedback(
            "Physical-input verification hook is unavailable; Enable Full is disabled.".into(),
        );
    }

    // Dedicated hidden-at-startup Orb/Pill/Panel window opened by Ctrl+Alt+Space.
    let surface = AriesSurfaceWindow::new()?;
    surface.set_dark_mode(prefs.borrow().dark_mode_override.unwrap_or(false));
    surface.set_full_mode(initial_full);
    surface.set_form(SurfaceForm::Pill);
    surface.set_state(SurfaceState::Idle);
    surface.set_model_label("Gemini".into());
    surface.set_model_is_local(false);

    // Confirmation prompt (Ask mode)
    let confirm = ConfirmPromptWindow::new()?;
    confirm.set_dark_mode(prefs.borrow().dark_mode_override.unwrap_or(false));
    let active_confirm: Rc<RefCell<Option<ConfirmationController>>> = Rc::new(RefCell::new(None));

    // Surface submit -> run through real permission gate & open Confirmation Prompt if needed.
    let surf_w = surface.as_weak();
    let conf_w = confirm.as_weak();
    let ac = active_confirm.clone();
    surface.on_submit(move |raw_text| {
        let text = raw_text.to_string();
        let mode = load_authorized_mode();
        let target_title = read_foreground_window_summary();
        let update = Update::Ready(Action::Text(text.clone()));
        let decision = evaluate_permission_gate(mode, &update, None, false);
        match decision {
            GateDecision::HardBlock(reason) => {
                if let Some(s) = surf_w.upgrade() {
                    s.set_state(SurfaceState::Failed);
                    s.set_status_title("Blocked by safety policy".into());
                    s.set_status_detail(format!("{reason:?}").into());
                }
            }
            GateDecision::Confirm(category) => {
                let target = TargetFingerprint {
                    app: "Active window".into(),
                    window_title: target_title.clone(),
                    window_id: 0,
                };
                let ctrl = ConfirmationController::new(
                    text,
                    target,
                    category,
                    ActionSource::Operator,
                    false,
                    false,
                );
                *ac.borrow_mut() = Some(ctrl.clone());
                if let Some(s) = surf_w.upgrade() {
                    s.set_state(SurfaceState::WaitingConfirmation);
                    s.set_status_title("Waiting for confirmation".into());
                    s.set_status_detail("Review the confirmation window (Deny is focused).".into());
                }
                if let Some(c) = conf_w.upgrade() {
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
            GateDecision::Allow => {
                if let Some(s) = surf_w.upgrade() {
                    s.set_state(SurfaceState::Planning);
                    s.set_status_title("Allowed by permission gate".into());
                    s.set_status_detail(format!("Ready to dispatch for: {target_title}").into());
                }
            }
        }
    });

    // Confirmation Allow once -> strictly verified by physical_gate!
    let conf_w = confirm.as_weak();
    let surf_w = surface.as_weak();
    let ac = active_confirm.clone();
    confirm.on_allow_once_clicked(move || {
        let mut slot = ac.borrow_mut();
        if let Some(ctrl) = slot.as_mut() {
            let current = TargetFingerprint {
                app: "Active window".into(),
                window_title: read_foreground_window_summary(),
                window_id: 0,
            };
            match ctrl.try_allow_once_with_physical_gate(&current) {
                Ok(()) => {
                    if let Some(c) = conf_w.upgrade() {
                        let _ = c.hide();
                    }
                    if let Some(s) = surf_w.upgrade() {
                        s.set_state(SurfaceState::Done);
                        s.set_status_title("Approved once".into());
                        s.set_status_detail("Physical input verified.".into());
                    }
                }
                Err(err) => {
                    if let Some(c) = conf_w.upgrade() {
                        c.set_decision_notice(err.plain_message().into());
                    }
                }
            }
        }
    });

    let conf_w = confirm.as_weak();
    let surf_w = surface.as_weak();
    let ac = active_confirm.clone();
    confirm.on_deny_clicked(move || {
        if let Some(ctrl) = ac.borrow_mut().as_mut() {
            ctrl.deny_via_escape();
        }
        if let Some(c) = conf_w.upgrade() {
            let _ = c.hide();
        }
        if let Some(s) = surf_w.upgrade() {
            s.set_state(SurfaceState::Stopped);
            s.set_status_title("Denied".into());
            s.set_status_detail("Action was denied.".into());
        }
    });

    // Surface step-back (Esc: Panel -> Pill -> hide back to resting).
    let surf_w = surface.as_weak();
    surface.on_step_back(move || {
        if let Some(s) = surf_w.upgrade() {
            if s.get_form() == SurfaceForm::Panel {
                s.set_form(SurfaceForm::Pill);
            } else {
                let _ = s.hide();
            }
        }
    });

    let surf_w = surface.as_weak();
    surface.on_form_requested(move |f| {
        if let Some(s) = surf_w.upgrade() {
            s.set_form(f);
        }
    });

    // Main window button opens the Pill surface.
    let surf_w = surface.as_weak();
    ui.on_open_command_bar(move || {
        if let Some(s) = surf_w.upgrade() {
            s.set_form(SurfaceForm::Pill);
            let _ = s.show();
        }
    });

    // Real Win32 system tray.
    let tray = platform_tray();
    let _ = tray.update(QuickPanel {
        active_route: Some("Google Gemini".into()),
        ..Default::default()
    });

    // Global Ctrl+Alt+Space hotkey -> opens the dedicated Orb/Pill/Panel surface!
    #[cfg(windows)]
    {
        let surf_w = surface.as_weak();
        if let Some(conflict) = start_global_bar_hotkey(
            &hotkey_label,
            stop_flag.clone(),
            move || {
                let surf_w = surf_w.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(s) = surf_w.upgrade() {
                        s.set_form(SurfaceForm::Pill);
                        let _ = s.show();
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
    let surf_w = surface.as_weak();
    let stop_tray = stop_flag.clone();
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
                            let w = surf_w.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(s) = w.upgrade() {
                                    s.set_form(SurfaceForm::Pill);
                                    let _ = s.show();
                                }
                            });
                        }
                        PanelAction::SwitchToAsk => {
                            let _ = store_ask_mode();
                            set_full_mode_indicator(false);
                            let _ = tray_for_loop.update(QuickPanel::default());
                            let w = ui_w.clone();
                            let sw = surf_w.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_full_mode_active(false);
                                }
                                if let Some(s) = sw.upgrade() {
                                    s.set_full_mode(false);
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

    // Save/remove API key in real Windows Credential Manager (off UI thread).
    let toml_save = toml_text.clone();
    let ui_w = ui.as_weak();
    ui.on_save_provider_key(move |_provider, raw_key| {
        let toml_c = toml_save.clone();
        let raw = raw_key.to_string();
        let w = ui_w.clone();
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

    let toml_rm = toml_text.clone();
    let ui_w = ui.as_weak();
    ui.on_remove_provider_key(move |_provider| {
        let toml_c = toml_rm.clone();
        let w = ui_w.clone();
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

    // Theme toggle + persist.
    let ui_w = ui.as_weak();
    let surf_w = surface.as_weak();
    let pr = prefs.clone();
    let pp = prefs_path.clone();
    ui.on_toggle_theme(move || {
        if let Some(ui) = ui_w.upgrade() {
            let dark = !ui.get_dark_mode();
            ui.set_dark_mode(dark);
            if let Some(s) = surf_w.upgrade() {
                s.set_dark_mode(dark);
            }
            pr.borrow_mut().dark_mode_override = Some(dark);
            let _ = pr.borrow().save_to(&pp);
        }
    });

    // Switch back to Ask (always allowed).
    let ui_w = ui.as_weak();
    let surf_w = surface.as_weak();
    let tray_ask = tray.clone();
    ui.on_switch_to_ask(move || {
        let _ = store_ask_mode();
        set_full_mode_indicator(false);
        let _ = tray_ask.update(QuickPanel::default());
        if let Some(ui) = ui_w.upgrade() {
            ui.set_full_mode_active(false);
            ui.set_key_feedback("Switched back to Ask mode.".into());
        }
        if let Some(s) = surf_w.upgrade() {
            s.set_full_mode(false);
        }
    });

    // Enable Full mode — strictly gated by real physical-input attestation!
    let ui_w = ui.as_weak();
    let surf_w = surface.as_weak();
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
                        "Full mode enabled. Press Ctrl+Alt+S or double-Esc to stop at any time."
                            .into(),
                    );
                }
                if let Some(s) = surf_w.upgrade() {
                    s.set_full_mode(true);
                }
            }
            Err(e) => {
                if let Some(ui) = ui_w.upgrade() {
                    ui.set_key_feedback(format!("Could not enable Full mode: {e}").into());
                }
            }
        }
    });

    // Auto-launch SetupWizardWindow on first run.
    let should_run_setup = !prefs.borrow().setup_completed && !prefs.borrow().setup_skipped;
    let setup_win = if should_run_setup {
        let sw = SetupWizardWindow::new()?;
        sw.set_dark_mode(prefs.borrow().dark_mode_override.unwrap_or(false));
        let local = detect_local_endpoints();
        let local_text = if local.is_empty() {
            "No Ollama (11434) or LM Studio (1234) detected right now.".to_string()
        } else {
            let names: Vec<String> = local.iter().map(|(n, a)| format!("{n} at {a}")).collect();
            format!("Detected: {}", names.join(", "))
        };
        sw.set_local_detected(local_text.into());

        let sc = Rc::new(RefCell::new(SetupWizardController::default()));
        let sw_w = sw.as_weak();
        let sc_p = sc.clone();
        sw.on_pick_provider(move |id, is_local| {
            sc_p.borrow_mut().pick_provider(id.as_str(), is_local);
            if let Some(w) = sw_w.upgrade() {
                w.set_selected_provider(if id == "gemini" { "Google Gemini" } else { "Local" }.into());
                w.set_step_index(if is_local { 3 } else { 2 });
            }
        });

        let sw_w = sw.as_weak();
        sw.on_save_key(move |raw| {
            let store = CredManStore::default();
            let msg = match save_provider_key(&store, "gemini", "GEMINI_API_KEY", raw.as_str()) {
                KeyOpResult::Saved { masked, .. } => format!("Saved: {masked}"),
                KeyOpResult::Rejected(r) => r.to_string(),
                KeyOpResult::Failed(e) => e,
                KeyOpResult::Removed { .. } => "Removed".into(),
            };
            if let Some(w) = sw_w.upgrade() {
                w.set_key_status(msg.into());
            }
        });

        let sw_w = sw.as_weak();
        let toml_sw = toml_text.clone();
        sw.on_test_connection(move || {
            let tc = toml_sw.clone();
            let w = sw_w.clone();
            thread::spawn(move || {
                let msg = match test_provider_http("gemini", &tc) {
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
                w.set_dry_run_action("Dry run observed foreground window (0 inputs sent)".into());
                w.set_dry_run_target(fg.into());
            }
        });

        let sw_w = sw.as_weak();
        let pr_c = prefs.clone();
        let pp_c = prefs_path.clone();
        sw.on_set_screenshot_consent(move |allow| {
            set_hosted_screenshot_consent(Some(allow));
            pr_c.borrow_mut().hosted_screenshot_consent = Some(allow);
            let _ = pr_c.borrow().save_to(&pp_c);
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
            pr_s.borrow_mut().setup_skipped = true;
            let _ = pr_s.borrow().save_to(&pp_s);
            if let Some(w) = sw_w.upgrade() {
                let _ = w.hide();
            }
        });

        let sw_w = sw.as_weak();
        let pr_f = prefs.clone();
        let pp_f = prefs_path.clone();
        sw.on_finish_setup(move || {
            pr_f.borrow_mut().setup_completed = true;
            pr_f.borrow_mut().setup_skipped = false;
            let _ = pr_f.borrow().save_to(&pp_f);
            if let Some(w) = sw_w.upgrade() {
                let _ = w.hide();
            }
        });

        let _ = sw.show();
        Some(sw)
    } else {
        None
    };

    let _keep_setup_alive = setup_win;
    ui.run()?;
    stop_flag.store(true, Ordering::Relaxed);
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
