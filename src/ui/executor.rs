//! Real command executor for the floating Aries surface (`Orb / Pill / Panel`).
//!
//! Routes submitted user commands through:
//! 1. Own-hotkey chord guard (`is_own_hotkey_chord`)
//! 2. `instant::match_intent` (offline fast path: `"open Notepad"`, `"scroll down"`,
//!    `"minimize this"`, `"close this"`, `"press ..."`, `"next/previous tab"`, `"zoom"`, `"type ..."`)
//! 3. Single Aries permission gate (`evaluate_permission_gate`) — hard blocks refuse in both
//!    modes; risky actions in Ask mode return `ExecutionResult::NeedsConfirmation` so the UI
//!    opens `ConfirmPromptWindow` (physical input required to approve).
//! 4. Previous-foreground focus restoration before sending input so Aries never targets itself.
//! 5. Append-only `ActionLogRecord` written to `%LOCALAPPDATA%\Aries\telemetry\action_log-*.jsonl`.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use uuid::Uuid;

use crate::{
    control::{
        Action, Update,
        permission::{
            ActionSource, GateDecision, PermissionMode, RiskCategory, evaluate_permission_gate,
            load_authorized_mode,
        },
    },
    desktop::{DesktopBackend, MouseButton, NormPoint},
    instant::{self, Intent},
    telemetry::{
        ActionLogRecord, ActionOutcome, JsonlLedger, TelemetryEvent, TelemetrySink,
        action_log::{now_unix_ms, redact_secrets},
    },
};

use super::is_own_hotkey_chord;

static MANUAL_PAUSED: AtomicBool = AtomicBool::new(false);

/// Set or clear manual pause state for instant typing commands.
pub fn set_manual_paused(paused: bool) {
    MANUAL_PAUSED.store(paused, Ordering::Release);
}

/// Return true while a user-initiated manual pause is active.
pub fn is_manual_paused() -> bool {
    MANUAL_PAUSED.load(Ordering::Acquire)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    Done { title: String, detail: String, model_calls: u32 },
    Failed { title: String, detail: String },
    Stopped { title: String, detail: String },
    DelegateModel { prompt: String },
    NeedsConfirmation {
        command_text: String,
        action_summary: String,
        category: RiskCategory,
        target_app: String,
        target_window: String,
        target_hwnd: Option<isize>,
    },
}

/// Pure check converting an `Intent` into a representative `Update` for the permission gate.
pub fn update_for_intent(intent: &Intent, _raw_text: &str) -> Update {
    match intent {
        Intent::Open { target } => Update::SemanticAction {
            intent: if target.starts_with("http://") || target.starts_with("https://") {
                "open_url".into()
            } else {
                "launch_app".into()
            },
            target: target.clone(),
            expected_effect: format!("Open {target}"),
        },
        Intent::Switch { target } => Update::SemanticAction {
            intent: "focus_window".into(),
            target: target.clone(),
            expected_effect: format!("Switch to {target}"),
        },
        Intent::Scroll { dx: _, dy, pages } => Update::Ready(Action::Scroll {
            target: crate::models::Target::Point(NormPoint { x: 0.5, y: 0.5 }),
            delta: if *dy != 0 { *dy } else { (*pages * 600.0) as i32 },
        }),
        Intent::RepeatScroll { dx: _, dy, scale } => Update::Ready(Action::Scroll {
            target: crate::models::Target::Point(NormPoint { x: 0.5, y: 0.5 }),
            delta: (*dy as f64 * *scale) as i32,
        }),
        Intent::Press { keys } => Update::Ready(Action::Key {
            chord: keys.iter().map(|s| (*s).to_string()).collect(),
        }),
        Intent::Click { button, count } => Update::Ready(Action::Click {
            target: crate::models::Target::Point(NormPoint { x: 0.5, y: 0.5 }),
            button: match button {
                instant::MouseClickButton::Left => MouseButton::Left,
                instant::MouseClickButton::Right => MouseButton::Right,
                instant::MouseClickButton::Middle => MouseButton::Middle,
            },
            count: *count,
        }),
        Intent::Type { text } => Update::Ready(Action::Text(text.clone())),
        Intent::Minimize => Update::SemanticAction {
            intent: "minimize_window".into(),
            target: "active".into(),
            expected_effect: "Minimize active window".into(),
        },
        Intent::Close => Update::SemanticAction {
            intent: "close_window".into(),
            target: "active".into(),
            expected_effect: "Close active window".into(),
        },
        Intent::CloseTab => Update::Ready(Action::Key {
            chord: vec!["ctrl".into(), "w".into()],
        }),
    }
}

/// Append an `ActionLogRecord` safely to `<data_dir>/telemetry/action_log-YYYY-MM-DD.jsonl`.
#[allow(clippy::too_many_arguments)]
pub fn log_action(
    data_dir: &Path,
    source: ActionSource,
    mode: PermissionMode,
    action_kind: &str,
    target_summary: &str,
    risk_category: Option<RiskCategory>,
    outcome: ActionOutcome,
    reason: Option<String>,
) {
    let Ok(ledger) = JsonlLedger::new(data_dir.join("telemetry")) else {
        return;
    };
    let clean_target = redact_secrets(target_summary);
    let sensitive_redacted = clean_target != target_summary;
    let rec = ActionLogRecord {
        timestamp_ms: now_unix_ms(),
        session_id: Uuid::new_v4().to_string(),
        source,
        permission_mode: mode,
        action_kind: action_kind.into(),
        target_summary: clean_target.chars().take(120).collect(),
        risk_category,
        outcome,
        sensitive_redacted,
        reason: reason.map(|r| redact_secrets(&r)),
    };
    let _ = ledger.record(TelemetryEvent::Action(rec));
}

/// Find the latest `action_log-*.jsonl` inside `<data_dir>/telemetry` (or `<data_dir>` fallback).
pub fn find_latest_telemetry_action_log(data_dir: &Path) -> Option<std::path::PathBuf> {
    for dir in [data_dir.join("telemetry"), data_dir.to_path_buf()] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut logs: Vec<std::path::PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("action_log-") && n.ends_with(".jsonl"))
            })
            .collect();
        logs.sort();
        if let Some(latest) = logs.pop() {
            return Some(latest);
        }
    }
    None
}

/// Execute a user command coming from the floating Pill/Panel honoring the 4 execution styles:
/// `"dry-run"` (preview only), `"guide"` (explain only), `"background"` (Ask mode), `"drive"` (Full mode if authorized).
/// Runs off the UI thread. Restores focus to `target_hwnd` before sending any input.
#[allow(clippy::too_many_arguments)]
pub fn execute_surface_command(
    raw_text: &str,
    target_hwnd: Option<isize>,
    target_title: &str,
    bar_hotkey: &str,
    stop_hotkey: &str,
    data_dir: &Path,
    stop_flag: &Arc<AtomicBool>,
    approved_once: bool,
    has_provider_ready: bool,
) -> CommandOutcome {
    execute_surface_command_with_style(
        raw_text,
        target_hwnd,
        target_title,
        bar_hotkey,
        stop_hotkey,
        data_dir,
        stop_flag,
        approved_once,
        has_provider_ready,
        "background",
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_surface_command_with_style(
    raw_text: &str,
    target_hwnd: Option<isize>,
    target_title: &str,
    bar_hotkey: &str,
    stop_hotkey: &str,
    data_dir: &Path,
    stop_flag: &Arc<AtomicBool>,
    approved_once: bool,
    has_provider_ready: bool,
    execution_style: &str,
) -> CommandOutcome {
    let text = raw_text.trim();
    if text.is_empty() {
        return CommandOutcome::Failed {
            title: "Type a command first".into(),
            detail: "Try \"open Notepad\", \"scroll down\", or \"minimize this\".".into(),
        };
    }
    if stop_flag.load(Ordering::Acquire) {
        release_all_modifiers();
        return CommandOutcome::Stopped {
            title: "Stopped".into(),
            detail: "Task was cancelled.".into(),
        };
    }

    // Honor the 4-way mode selector consistently for instant commands too.
    let mode = if execution_style == "drive" && load_authorized_mode() == PermissionMode::Full {
        PermissionMode::Full
    } else {
        PermissionMode::Ask
    };

    // Also allow plain `"open notepad"` / `"open calc"` / `"launch ..."` reliably even if
    // capitalization differs.
    let intent = match_surface_intent(text, target_title);

    let Some(intent) = intent else {
        // Run the permission gate even for non-instant text (blocks escalation / download-pipe).
        let check = Update::Ready(Action::Text(text.to_string()));
        if let GateDecision::HardBlock(reason) = evaluate_permission_gate(mode, &check, None, false)
        {
            log_action(
                data_dir,
                ActionSource::Operator,
                mode,
                "blocked",
                text,
                None,
                ActionOutcome::ModeBlocked,
                Some(reason.message().into()),
            );
            return CommandOutcome::Failed {
                title: "Blocked by safety policy".into(),
                detail: reason.message().into(),
            };
        }
        return if !has_provider_ready {
            CommandOutcome::Failed {
                title: "Offline commands only".into(),
                detail: "No API key or local model is ready for multi-step tasks. Try \"open Notepad\", \"scroll down\", or \"minimize this\", or open Models to configure a provider.".into(),
            }
        } else {
            CommandOutcome::DelegateModel {
                prompt: text.to_string(),
            }
        };
    };

    // Guard against synthesizing Aries's own hotkeys.
    if let Intent::Press { ref keys } = intent {
        let chord = keys.join("+");
        if is_own_hotkey_chord(&chord, bar_hotkey, stop_hotkey) {
            log_action(
                data_dir,
                ActionSource::Instant,
                mode,
                "key",
                &chord,
                None,
                ActionOutcome::Blocked,
                Some("Cannot synthesize Aries own hotkey".into()),
            );
            return CommandOutcome::Failed {
                title: "Blocked hotkey".into(),
                detail: "Aries cannot press its own command bar or stop shortcut.".into(),
            };
        }
    }

    // Check own-window guard on window-targeting commands.
    let target_is_own = target_hwnd.is_some_and(is_own_window_raw);
    let targets_active_window = matches!(
        intent,
        Intent::Minimize | Intent::Close | Intent::Scroll { .. } | Intent::RepeatScroll { .. }
            | Intent::Press { .. } | Intent::CloseTab | Intent::Type { .. } | Intent::Click { .. }
    );
    let update = update_for_intent(&intent, text);
    let gate = evaluate_permission_gate(
        mode,
        &update,
        None,
        targets_active_window && target_is_own && !matches!(intent, Intent::Open { .. }),
    );
    if let GateDecision::HardBlock(reason) = gate {
        log_action(
            data_dir,
            ActionSource::Instant,
            mode,
            "instant",
            text,
            None,
            ActionOutcome::Blocked,
            Some(reason.message().into()),
        );
        return CommandOutcome::Failed {
            title: "Blocked by safety policy".into(),
            detail: reason.message().into(),
        };
    }

    // In Preview (dry-run) or Guide mode, NEVER dispatch real clicks, keys, or window ops.
    if execution_style == "dry-run" {
        log_action(
            data_dir,
            ActionSource::Instant,
            mode,
            "preview",
            text,
            None,
            ActionOutcome::Allowed,
            Some("Preview only — no input sent".into()),
        );
        return CommandOutcome::Done {
            title: "Preview only".into(),
            detail: format!("Would run: {text} (no clicks or typing sent)."),
            model_calls: 0,
        };
    }
    if execution_style == "guide" {
        log_action(
            data_dir,
            ActionSource::Instant,
            mode,
            "guide",
            text,
            None,
            ActionOutcome::Allowed,
            Some("Guide mode — desktop input disabled".into()),
        );
        return CommandOutcome::Done {
            title: "Guide mode".into(),
            detail: format!("Next step for you: {text} (desktop input disabled)."),
            model_calls: 0,
        };
    }

    // In Ask mode, confirm closing windows or risky gate categories before acting.
    if !approved_once && mode == PermissionMode::Ask {
        let confirm_cat = match gate {
            GateDecision::Confirm(cat) => Some(cat),
            GateDecision::Allow if matches!(intent, Intent::Close) => Some(RiskCategory::Deleting),
            _ => None,
        };
        if let Some(category) = confirm_cat {
            log_action(
                data_dir,
                ActionSource::Instant,
                mode,
                "confirm",
                text,
                Some(category),
                ActionOutcome::WaitingConfirmation,
                Some("Ask mode confirmation required".into()),
            );
            return CommandOutcome::NeedsConfirmation {
                command_text: text.to_string(),
                action_summary: text.to_string(),
                category,
                target_app: "Active window".into(),
                target_window: target_title.to_string(),
                target_hwnd,
            };
        }
    }

    // Check cancellation before dispatching.
    if stop_flag.load(Ordering::Acquire) {
        release_all_modifiers();
        return CommandOutcome::Stopped {
            title: "Stopped".into(),
            detail: "Stopped before sending input.".into(),
        };
    }

    // Execute real desktop action through the single gate-protected input/native layer!
    let exec_res = dispatch_instant_win32(&intent, target_hwnd, mode, stop_flag);
    match exec_res {
        Ok((kind, title, detail)) => {
            log_action(
                data_dir,
                ActionSource::Instant,
                mode,
                kind,
                text,
                None,
                ActionOutcome::Dispatched,
                None,
            );
            CommandOutcome::Done {
                title,
                detail,
                model_calls: 0,
            }
        }
        Err(err) if stop_flag.load(Ordering::Acquire) => {
            release_all_modifiers();
            log_action(
                data_dir,
                ActionSource::Instant,
                mode,
                "instant",
                text,
                None,
                ActionOutcome::Stopped,
                Some(err),
            );
            CommandOutcome::Stopped {
                title: "Stopped".into(),
                detail: "Action cancelled by Stop hotkey.".into(),
            }
        }
        Err(err) => {
            release_all_modifiers();
            log_action(
                data_dir,
                ActionSource::Instant,
                mode,
                "instant",
                text,
                None,
                ActionOutcome::Failed,
                Some(err.clone()),
            );
            CommandOutcome::Failed {
                title: "Action failed".into(),
                detail: err,
            }
        }
    }
}

/// Match instant commands, also accepting short friendly aliases like `"open notepad"`.
pub fn match_surface_intent(text: &str, active_app: &str) -> Option<Intent> {
    let app = if active_app.is_empty() {
        None
    } else {
        Some(active_app)
    };
    if let Some(intent) = instant::match_intent(text, None, Instant::now(), app) {
        return Some(intent);
    }
    let trimmed = text.trim().trim_end_matches(['.', '!', '?']);
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["open ", "launch ", "start "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let name = trimmed[prefix.len()..].trim();
            if !name.is_empty()
                && name.len() <= 60
                && !name.contains(['&', '|', ';', '`', '$', '\r', '\n'])
                && !rest.contains(" and ")
                && !rest.contains(" then ")
            {
                return Some(Intent::Open {
                    target: name.to_string(),
                });
            }
        }
    }
    None
}

#[cfg(windows)]
fn is_own_window_raw(hwnd: isize) -> bool {
    crate::desktop::win32::is_own_window_id(&format!("0x{:x}", hwnd as usize))
}
#[cfg(not(windows))]
fn is_own_window_raw(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
pub fn release_all_modifiers() {
    crate::desktop::win32::release_all_modifiers();
}
#[cfg(not(windows))]
pub fn release_all_modifiers() {}

#[cfg(windows)]
fn restore_foreground(target_hwnd: Option<isize>) -> Result<isize, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, IsIconic, IsWindow, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    let Some(raw) = target_hwnd else {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() {
            return Err("No target window is active. Switch to a window first.".into());
        }
        let val = fg as isize;
        if is_own_window_raw(val) {
            return Err("Blocked: Aries cannot act on its own window.".into());
        }
        return Ok(val);
    };
    if is_own_window_raw(raw) {
        return Err("Blocked: Aries cannot act on its own window.".into());
    }
    let hwnd = raw as windows_sys::Win32::Foundation::HWND;
    unsafe {
        if IsWindow(hwnd) == 0 {
            return Err("The previous window was closed.".into());
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    std::thread::sleep(Duration::from_millis(80));
    Ok(raw)
}

#[cfg(windows)]
struct InstantCursorGuard;

#[cfg(windows)]
impl InstantCursorGuard {
    fn show_at_hwnd(hwnd: isize, typing: bool, clicking: bool) -> Self {
        use windows_sys::Win32::{
            Foundation::RECT,
            UI::WindowsAndMessaging::GetWindowRect,
        };
        let mut r = RECT::default();
        unsafe {
            if GetWindowRect(hwnd as windows_sys::Win32::Foundation::HWND, &mut r) != 0 {
                let cx = (r.left + r.right) / 2;
                let cy = (r.top + r.bottom) / 2;
                crate::overlay::hud_snapshot::set_aries_cursor(Some(
                    crate::overlay::hud_snapshot::AriesCursorSnapshot {
                        x: cx,
                        y: cy,
                        clicking,
                        typing,
                        scale_factor: 1.0,
                    },
                ));
                let w = r.right.saturating_sub(r.left) as u32;
                let h = r.bottom.saturating_sub(r.top) as u32;
                if w > 0 && h > 0 {
                    crate::overlay::hud_snapshot::set_action_highlight(Some(
                        crate::overlay::hud_snapshot::ActionHighlight {
                            rect: crate::desktop::Rect {
                                x: r.left,
                                y: r.top,
                                width: w,
                                height: h,
                            },
                            guide_only: false,
                        },
                    ));
                }
            }
        }
        Self
    }
}

#[cfg(windows)]
impl Drop for InstantCursorGuard {
    fn drop(&mut self) {
        crate::overlay::hud_snapshot::set_aries_cursor(None);
        crate::overlay::hud_snapshot::set_action_highlight(None);
    }
}

#[cfg(windows)]
fn dispatch_instant_win32(
    intent: &Intent,
    target_hwnd: Option<isize>,
    mode: PermissionMode,
    stop_flag: &Arc<AtomicBool>,
) -> Result<(&'static str, String, String), String> {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::{
            Input::KeyboardAndMouse::VK_CONTROL,
            WindowsAndMessaging::{GetWindowRect, SetCursorPos},
        },
    };

    match intent {
        Intent::Open { target } => {
            let _cursor = target_hwnd.map(|hwnd| InstantCursorGuard::show_at_hwnd(hwnd, false, false));
            let t = target.clone();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("Could not start runtime: {e}"))?;
            if t.starts_with("http://") || t.starts_with("https://") {
                let desktop = crate::desktop::Win32Desktop::new()
                    .map_err(|e| format!("Desktop unavailable: {e}"))?;
                let cancel = tokio_util::sync::CancellationToken::new();
                rt.block_on(desktop.open_url(&t, cancel))
                    .map_err(|e| format!("Could not open URL: {e}"))?;
            } else {
                rt.block_on(crate::desktop::win32::launch_app(&t))
                    .map_err(|e| format!("Could not open {t}: {e}"))?;
            }
            Ok((
                "open",
                format!("Opened {t}"),
                "0 model calls · instant command".into(),
            ))
        }
        Intent::Switch { target } => {
            let _cursor = target_hwnd.map(|hwnd| InstantCursorGuard::show_at_hwnd(hwnd, false, false));
            let t = target.clone();
            if crate::desktop::win32::is_own_window_id(&t) {
                return Err(crate::control::HardBlockReason::OwnWindow.message().into());
            }
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("Could not start runtime: {e}"))?;
            let desktop = crate::desktop::Win32Desktop::new()
                .map_err(|e| format!("Desktop unavailable: {e}"))?;
            let focused = rt
                .block_on(crate::desktop::DesktopBackend::focus_window_by_id(&desktop, &t))
                .map_err(|e| format!("Could not switch to {t}: {e}"))?;
            if !focused {
                return Err(format!("No open window matched {t}"));
            }
            Ok((
                "switch",
                format!("Switched to {t}"),
                "0 model calls · instant command".into(),
            ))
        }
        Intent::Minimize => {
            let hwnd = restore_foreground(target_hwnd)?;
            let _cursor = InstantCursorGuard::show_at_hwnd(hwnd, false, false);
            let id = format!("0x{:x}", hwnd as usize);
            crate::control::native::gated_window_op(mode, "minimize_window", &id)
                .map_err(|e| format!("Could not minimize window: {e}"))?;
            Ok((
                "minimize",
                "Minimized window".into(),
                "0 model calls · instant command".into(),
            ))
        }
        Intent::Close => {
            let hwnd = restore_foreground(target_hwnd)?;
            let _cursor = InstantCursorGuard::show_at_hwnd(hwnd, false, false);
            let id = format!("0x{:x}", hwnd as usize);
            crate::control::native::gated_window_op(mode, "close_window", &id)
                .map_err(|e| format!("Could not close window: {e}"))?;
            Ok((
                "close",
                "Closed window".into(),
                "0 model calls · instant command".into(),
            ))
        }
        Intent::Scroll { dx: _, dy, pages } => {
            let hwnd = restore_foreground(target_hwnd)?;
            let _cursor = InstantCursorGuard::show_at_hwnd(hwnd, false, false);
            let mut r = RECT::default();
            unsafe {
                if GetWindowRect(hwnd as windows_sys::Win32::Foundation::HWND, &mut r) != 0 {
                    let cx = (r.left + r.right) / 2;
                    let cy = (r.top + r.bottom) / 2;
                    SetCursorPos(cx, cy);
                }
            }
            // Win32 WHEEL_DELTA: positive = scroll up, negative = scroll down.
            let total_notches = if *pages != 0.0 {
                (*pages * 6.0).round() as i32
            } else {
                (*dy / instant::NOTCH_PX).clamp(-20, 20)
            };
            crate::desktop::win32::wheel(-total_notches)
                .map_err(|e| format!("Scroll failed: {e}"))?;
            let dir = if total_notches >= 0 { "down" } else { "up" };
            Ok((
                "scroll",
                format!("Scrolled {dir}"),
                format!("{} notch(es) · 0 model calls · instant", total_notches.abs()),
            ))
        }
        Intent::CloseTab => {
            let hwnd = restore_foreground(target_hwnd)?;
            let _cursor = InstantCursorGuard::show_at_hwnd(hwnd, false, true);
            crate::desktop::win32::send_vk_chord(&[VK_CONTROL, b'W' as u16])
                .map_err(|e| format!("Key chord failed: {e}"))?;
            Ok((
                "press",
                "Closed tab".into(),
                "Ctrl+W · 0 model calls · instant".into(),
            ))
        }
        Intent::Press { keys } => {
            let hwnd = restore_foreground(target_hwnd)?;
            let _cursor = InstantCursorGuard::show_at_hwnd(hwnd, true, false);
            let mut vks = Vec::new();
            for k in keys {
                vks.push(resolve_key_vk(k)?);
            }
            crate::desktop::win32::send_vk_chord(&vks)
                .map_err(|e| format!("Key chord failed: {e}"))?;
            Ok((
                "press",
                format!("Pressed {}", keys.join("+")),
                "0 model calls · instant command".into(),
            ))
        }
        Intent::Type { text } => {
            let target = restore_foreground(target_hwnd)?;
            let _cursor = InstantCursorGuard::show_at_hwnd(target, true, false);
            let target_raw = target as windows_sys::Win32::Foundation::HWND;
            for ch in text.chars() {
                loop {
                    if stop_flag.load(Ordering::Acquire) {
                        crate::control::physical_gate::set_waiting_for_user(false);
                        return Err("Stopped during typing".into());
                    }
                    unsafe {
                        use windows_sys::Win32::UI::WindowsAndMessaging::{
                            GetForegroundWindow, IsWindow,
                        };
                        if IsWindow(target_raw) == 0 {
                            crate::control::physical_gate::set_waiting_for_user(false);
                            return Err("The target window was closed while typing.".into());
                        }
                        let fg = GetForegroundWindow();
                        let wrong_win = fg != target_raw || is_own_window_raw(fg as isize);
                        let user_typing = crate::control::physical_gate::is_user_typing_within(
                            crate::control::physical_gate::USER_TYPING_QUIET_MS,
                        );
                        if is_manual_paused() || wrong_win || user_typing {
                            if !is_manual_paused() {
                                crate::control::physical_gate::set_waiting_for_user(true);
                            }
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                        crate::control::physical_gate::set_waiting_for_user(false);
                        break;
                    }
                }
                crate::desktop::win32::type_char(ch)
                    .map_err(|e| format!("Typing failed: {e}"))?;
                std::thread::sleep(Duration::from_millis(15));
            }
            Ok((
                "type",
                "Typed text".into(),
                format!("{} char(s) · 0 model calls · instant", text.chars().count()),
            ))
        }
        _ => Err("Command needs a mouse target or model plan.".into()),
    }
}

#[cfg(not(windows))]
fn dispatch_instant_win32(
    _intent: &Intent,
    _target_hwnd: Option<isize>,
    _mode: PermissionMode,
    _stop_flag: &Arc<AtomicBool>,
) -> Result<(&'static str, String, String), String> {
    Err("Windows only".into())
}

#[cfg(windows)]
fn resolve_key_vk(k: &str) -> Result<u16, String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_CONTROL, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
    };
    match k.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Ok(VK_CONTROL),
        "alt" => Ok(VK_MENU),
        "shift" => Ok(VK_SHIFT),
        "tab" => Ok(VK_TAB),
        "enter" | "return" => Ok(VK_RETURN),
        "esc" | "escape" => Ok(0x1B),
        "space" => Ok(0x20),
        "left" => Ok(0x25),
        "up" => Ok(0x26),
        "right" => Ok(0x27),
        "down" => Ok(0x28),
        "=" | "+" | "plus" => Ok(0xBB),
        "-" | "minus" => Ok(0xBD),
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_lowercase() || b.is_ascii_digit() {
                Ok(b.to_ascii_uppercase() as u16)
            } else {
                Err(format!("Unsupported key: {k}"))
            }
        }
        _ => Err(format!("Unsupported key: {k}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_open_notepad_scroll_down_and_minimize_this() {
        assert!(matches!(
            match_surface_intent("open Notepad", ""),
            Some(Intent::Open { target }) if target.eq_ignore_ascii_case("notepad")
        ));
        assert!(matches!(
            match_surface_intent("scroll down", ""),
            Some(Intent::Scroll { dy, .. }) if dy > 0
        ));
        assert_eq!(
            match_surface_intent("minimize this", ""),
            Some(Intent::Minimize)
        );
    }

    #[test]
    fn blocks_escalation_and_own_hotkeys_in_executor() {
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let res = execute_surface_command(
            "press alt+s",
            None,
            "Notepad",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            false,
        );
        assert!(matches!(res, CommandOutcome::Failed { title, .. } if title.contains("Blocked")));
    }

    #[test]
    fn preview_and_guide_modes_never_execute_instant_actions() {
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let preview = execute_surface_command_with_style(
            "open Notepad",
            None,
            "",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            false,
            "dry-run",
        );
        assert!(matches!(preview, CommandOutcome::Done { title, .. } if title == "Preview only"));

        let guide = execute_surface_command_with_style(
            "scroll down",
            None,
            "Chrome",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            false,
            "guide",
        );
        assert!(matches!(guide, CommandOutcome::Done { title, .. } if title == "Guide mode"));
    }

    #[test]
    fn finds_action_log_inside_telemetry_subdir() {
        let dir = tempfile::tempdir().unwrap();
        let tel = dir.path().join("telemetry");
        std::fs::create_dir_all(&tel).unwrap();
        let p = tel.join("action_log-2026-12-25.jsonl");
        std::fs::write(&p, "{}\n").unwrap();
        assert_eq!(find_latest_telemetry_action_log(dir.path()), Some(p));
    }

    #[cfg(windows)]
    #[test]
    fn resolve_key_vk_rejects_punctuation_ascii_cast_traps() {
        assert_eq!(resolve_key_vk("a").unwrap(), b'A' as u16);
        assert_eq!(resolve_key_vk("9").unwrap(), b'9' as u16);
        assert!(resolve_key_vk(".").is_err());
        assert!(resolve_key_vk(",").is_err());
        assert!(resolve_key_vk("/").is_err());
        assert!(resolve_key_vk("%").is_err());
    }
}
