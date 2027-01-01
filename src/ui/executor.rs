//! Command adapter for the floating Aries surface (`Orb / Pill / Panel`).
//!
//! Submits user commands through the single in-process `Host` control plane
//! (`Host` -> `ControlHandle` -> `Owner` -> `instant::parse_aries` / Brain ->
//! `PolicyGate` / permission gate / preflight / `Driver` / verification / logging).
//!
//! This module contains no Win32 input injection, no foreign-window focus or show
//! calls, no independent permission gating, and no parallel instant parser.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use uuid::Uuid;

use crate::{
    control::{
        CommandOrigin, CommandOutcome as ControlCommandOutcome, ExecutionMode, PauseCause,
        SessionState,
        permission::{ActionSource, PermissionMode, RiskCategory},
    },
    host::{Host, HostError},
    telemetry::{
        ActionLogRecord, ActionOutcome, JsonlLedger, TelemetryEvent, TelemetrySink,
        action_log::{now_unix_ms, redact_secrets},
    },
};

static MANUAL_PAUSED: AtomicBool = AtomicBool::new(false);

/// Set or clear manual pause state for surface status coordination.
pub fn set_manual_paused(paused: bool) {
    MANUAL_PAUSED.store(paused, Ordering::Release);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    Done {
        title: String,
        detail: String,
        model_calls: u32,
    },
    Failed {
        title: String,
        detail: String,
    },
    Stopped {
        title: String,
        detail: String,
    },
    DelegateModel {
        prompt: String,
    },
    NeedsConfirmation {
        command_text: String,
        action_summary: String,
        category: RiskCategory,
        target_app: String,
        target_window: String,
        target_hwnd: Option<isize>,
    },
}

/// Map the UI execution style selector to the control-plane `ExecutionMode`.
/// Permission elevation (Ask vs. Full) is never decided here; it lives exclusively
/// in the control runtime's authorized permission state.
pub fn execution_mode_for_style(execution_style: &str) -> ExecutionMode {
    match execution_style {
        "dry-run" => ExecutionMode::DryRun,
        "guide" => ExecutionMode::Guide,
        "background" | "drive" => ExecutionMode::Standard,
        _ => ExecutionMode::Standard,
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

/// Submit a user command from the floating Pill/Panel through `Host` with default
/// `"background"` execution style. Must run off the UI thread.
#[allow(clippy::too_many_arguments)]
pub fn execute_surface_command(
    host: &dyn Host,
    runtime_handle: &tokio::runtime::Handle,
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
        host,
        runtime_handle,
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

/// Submit a user command from the floating Pill/Panel through `Host`, honoring the
/// 4 execution styles:
/// `"dry-run"` (preview only), `"guide"` (explain only), `"background"` (Standard),
/// and `"drive"` (Standard; Full mode only when sealed-authorized in control).
///
/// Must run off the UI thread. All parsing, permission gating, own-window checks,
/// preflight, verification, modifier release, and action logging happen in control.
#[allow(clippy::too_many_arguments)]
pub fn execute_surface_command_with_style(
    host: &dyn Host,
    runtime_handle: &tokio::runtime::Handle,
    raw_text: &str,
    _target_hwnd: Option<isize>,
    _target_title: &str,
    _bar_hotkey: &str,
    _stop_hotkey: &str,
    _data_dir: &Path,
    stop_flag: &Arc<AtomicBool>,
    _approved_once: bool,
    _has_provider_ready: bool,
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
        let _ = runtime_handle.block_on(host.stop());
        return CommandOutcome::Stopped {
            title: "Stopped".into(),
            detail: "Task was cancelled.".into(),
        };
    }

    // Apply the requested execution mode before submitting; refuse to dispatch if
    // the control plane cannot apply the mode so we never run less strictly than asked.
    // A previous user-initiated Pause/Stop left Owner in Paused or Terminated; recover
    // once because the user is explicitly submitting a brand-new command. Safety
    // pauses (physical takeover, review rejection, ...) are never auto-resumed here.
    let mode = execution_mode_for_style(execution_style);
    if let Err(detail) = recover_for_new_command(host, runtime_handle) {
        return CommandOutcome::Failed {
            title: "Action failed".into(),
            detail,
        };
    }
    if let Err(err) = runtime_handle.block_on(host.set_execution_mode(mode)) {
        return CommandOutcome::Failed {
            title: "Action failed".into(),
            detail: format!("Could not set execution mode: {err}"),
        };
    }

    // Re-check cancellation right before submitting to control.
    if stop_flag.load(Ordering::Acquire) {
        let _ = runtime_handle.block_on(host.stop());
        return CommandOutcome::Stopped {
            title: "Stopped".into(),
            detail: "Stopped before sending input.".into(),
        };
    }

    let mut result =
        runtime_handle.block_on(host.command(CommandOrigin::LocalText, text.to_string()));
    if !stop_flag.load(Ordering::Acquire)
        && matches!(
            result,
            Err(HostError::Blocked(
                SessionState::Paused | SessionState::Terminated
            ))
        )
    {
        // A pause/stop landed between the status check and dispatch. The blocked
        // command was never dispatched; re-check the cause before one retry.
        match recover_for_new_command(host, runtime_handle) {
            Ok(true) => {
                if let Err(err) = runtime_handle.block_on(host.set_execution_mode(mode)) {
                    return CommandOutcome::Failed {
                        title: "Action failed".into(),
                        detail: format!("Could not set execution mode: {err}"),
                    };
                }
                result = runtime_handle
                    .block_on(host.command(CommandOrigin::LocalText, text.to_string()));
            }
            Ok(false) => {}
            Err(detail) => {
                return CommandOutcome::Failed {
                    title: "Action failed".into(),
                    detail,
                };
            }
        }
    }
    map_control_result(text, execution_style, stop_flag, result)
}

/// A brand-new user command may recover a pause the user caused themselves
/// (Pause hotkey/manual pause) or a session stopped by Stop. Safety pauses
/// (physical takeover, external input, monitor loss, no progress, review
/// rejection) stay paused until the user resumes from Aries.
fn auto_recoverable_pause(cause: Option<PauseCause>) -> bool {
    matches!(cause, None | Some(PauseCause::Operator))
}

/// Make the session dispatchable for a brand-new user command, or explain why
/// it cannot be recovered. If status cannot be read, recovery is skipped and
/// control decides (it refuses a paused session).
fn recover_for_new_command(
    host: &dyn Host,
    runtime_handle: &tokio::runtime::Handle,
) -> Result<bool, String> {
    let status = match runtime_handle.block_on(host.status()) {
        Ok(status) => status,
        Err(_) => return Ok(false),
    };
    match status.state {
        SessionState::Paused => {
            if !auto_recoverable_pause(status.pause_cause) {
                let cause = status
                    .pause_cause
                    .map(|cause| format!("{cause:?}"))
                    .unwrap_or_else(|| "error".into());
                return Err(format!(
                    "Session is paused for safety ({cause}). Resume from Aries before sending a new command."
                ));
            }
            runtime_handle
                .block_on(host.resume())
                .map_err(|err| format!("Could not resume session: {err}"))?;
            Ok(true)
        }
        SessionState::Terminated => {
            runtime_handle
                .block_on(host.reset_session())
                .map_err(|err| format!("Could not reset session: {err}"))?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn map_control_result(
    text: &str,
    execution_style: &str,
    stop_flag: &Arc<AtomicBool>,
    result: Result<ControlCommandOutcome, HostError>,
) -> CommandOutcome {
    match result {
        Ok(ControlCommandOutcome::Planned) | Ok(ControlCommandOutcome::Completed)
            if execution_style == "dry-run" =>
        {
            CommandOutcome::Done {
                title: "Preview only".into(),
                detail: format!("Would run: {text} (no clicks or typing sent)."),
                model_calls: 0,
            }
        }
        Ok(ControlCommandOutcome::Planned) | Ok(ControlCommandOutcome::Completed)
            if execution_style == "guide" =>
        {
            CommandOutcome::Done {
                title: "Guide mode".into(),
                detail: format!("Next step for you: {text} (desktop input disabled)."),
                model_calls: 0,
            }
        }
        Ok(ControlCommandOutcome::Planned) => CommandOutcome::Done {
            title: "Planned".into(),
            detail: format!("Planned: {text}"),
            model_calls: 0,
        },
        Ok(ControlCommandOutcome::Completed) => CommandOutcome::Done {
            title: "Done".into(),
            detail: text.to_string(),
            model_calls: 0,
        },
        Ok(ControlCommandOutcome::AppliedUnverified) => CommandOutcome::Done {
            title: "Done (unverified)".into(),
            detail: format!("{text} — sent, awaiting verification."),
            model_calls: 0,
        },
        Ok(ControlCommandOutcome::Stopped) | Ok(ControlCommandOutcome::Cancelled) => {
            CommandOutcome::Stopped {
                title: "Stopped".into(),
                detail: "Task was cancelled.".into(),
            }
        }
        Ok(ControlCommandOutcome::Failed) => CommandOutcome::Failed {
            title: "Action failed".into(),
            detail: "The control plane refused or could not complete this command.".into(),
        },
        Err(HostError::Blocked(SessionState::Terminated | SessionState::Paused)) => {
            CommandOutcome::Stopped {
                title: "Stopped".into(),
                detail: "Task was cancelled.".into(),
            }
        }
        Err(HostError::Blocked(state)) => CommandOutcome::Failed {
            title: "Blocked by safety policy".into(),
            detail: format!("Action blocked by session state ({state:?})."),
        },
        Err(HostError::Busy(owner)) => CommandOutcome::Failed {
            title: "Control busy".into(),
            detail: format!("Another task is currently active ({owner:?})."),
        },
        Err(HostError::Invalid(msg)) => CommandOutcome::Failed {
            title: "Blocked by safety policy".into(),
            detail: msg,
        },
        Err(_) if stop_flag.load(Ordering::Acquire) => CommandOutcome::Stopped {
            title: "Stopped".into(),
            detail: "Action cancelled by Stop hotkey.".into(),
        },
        Err(err) => CommandOutcome::Failed {
            title: "Action failed".into(),
            detail: err.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use futures::future::BoxFuture;

    use crate::{
        control::{ControlStatus, Envelope, GrantOwner, SessionResetOutcome, Update},
        desktop::{CaptureRequest, Rect},
        host::{HostObservation, SubmissionOutcome},
    };

    #[derive(Default)]
    struct FakeHostState {
        modes: Vec<ExecutionMode>,
        commands: Vec<(CommandOrigin, String)>,
        stop_calls: usize,
        resume_calls: usize,
        reset_calls: usize,
        blocked_once: Option<SessionState>,
        next_mode_err: Option<String>,
        next_command_res: Option<Result<ControlCommandOutcome, String>>,
        status: Option<(SessionState, Option<PauseCause>)>,
        resume_err: Option<String>,
        reset_err: Option<String>,
    }

    struct FakeHost {
        state: Mutex<FakeHostState>,
    }

    impl FakeHost {
        fn new() -> Self {
            Self {
                state: Mutex::new(FakeHostState::default()),
            }
        }

        fn with_outcome(outcome: ControlCommandOutcome) -> Self {
            Self {
                state: Mutex::new(FakeHostState {
                    next_command_res: Some(Ok(outcome)),
                    ..Default::default()
                }),
            }
        }

        fn with_mode_error(msg: &str) -> Self {
            Self {
                state: Mutex::new(FakeHostState {
                    next_mode_err: Some(msg.into()),
                    ..Default::default()
                }),
            }
        }
    }

    impl Host for FakeHost {
        fn status(&self) -> BoxFuture<'_, Result<ControlStatus, HostError>> {
            let status = self.state.lock().unwrap().status;
            Box::pin(async move {
                let Some((state, pause_cause)) = status else {
                    return Err(HostError::Unavailable("unused".into()));
                };
                Ok(ControlStatus {
                    supervision: None,
                    state,
                    session_id: "test-session".into(),
                    generation_id: 1,
                    scene_revision: 1,
                    observation_id: None,
                    next_seq: 1,
                    review_id: None,
                    execution_epoch: Default::default(),
                    grant_owner: None,
                    pause_cause,
                    error_pause: false,
                    permission_mode: Default::default(),
                })
            })
        }

        fn observe(
            &self,
            _request: CaptureRequest,
            _roi: Option<Rect>,
        ) -> BoxFuture<'_, Result<HostObservation, HostError>> {
            Box::pin(async { Err(HostError::Unavailable("unused".into())) })
        }

        fn submit(
            &self,
            _owner: Option<GrantOwner>,
            _envelope: Envelope,
            _update: Update,
        ) -> BoxFuture<'_, Result<SubmissionOutcome, HostError>> {
            Box::pin(async { Err(HostError::Unavailable("unused".into())) })
        }

        fn pause(&self) -> BoxFuture<'_, Result<(), HostError>> {
            Box::pin(async { Ok(()) })
        }

        fn resume(&self) -> BoxFuture<'_, Result<(), HostError>> {
            let mut st = self.state.lock().unwrap();
            st.resume_calls += 1;
            let err = st.resume_err.take();
            Box::pin(async move {
                match err {
                    Some(msg) => Err(HostError::Unavailable(msg)),
                    None => Ok(()),
                }
            })
        }

        fn stop(&self) -> BoxFuture<'_, Result<(), HostError>> {
            self.state.lock().unwrap().stop_calls += 1;
            Box::pin(async { Ok(()) })
        }

        fn reset_session(&self) -> BoxFuture<'_, Result<SessionResetOutcome, HostError>> {
            let mut st = self.state.lock().unwrap();
            st.reset_calls += 1;
            let err = st.reset_err.take();
            Box::pin(async move {
                if let Some(msg) = err {
                    return Err(HostError::Unavailable(msg));
                }
                Ok(SessionResetOutcome::Reset {
                    session_id: "new".into(),
                    reason: crate::control::SessionResetReason::UserRequested,
                })
            })
        }

        fn command(
            &self,
            origin: CommandOrigin,
            text: String,
        ) -> BoxFuture<'_, Result<ControlCommandOutcome, HostError>> {
            let mut st = self.state.lock().unwrap();
            st.commands.push((origin, text));
            if let Some(blocked) = st.blocked_once.take() {
                return Box::pin(async move { Err(HostError::Blocked(blocked)) });
            }
            let res = match st.next_command_res.take() {
                Some(Ok(outcome)) => Ok(outcome),
                Some(Err(msg)) => Err(HostError::Invalid(msg)),
                None => Ok(ControlCommandOutcome::Completed),
            };
            Box::pin(async move { res })
        }

        fn set_execution_mode(
            &self,
            mode: ExecutionMode,
        ) -> BoxFuture<'_, Result<(), HostError>> {
            let mut st = self.state.lock().unwrap();
            if let Some(msg) = st.next_mode_err.take() {
                return Box::pin(async move { Err(HostError::Unavailable(msg)) });
            }
            st.modes.push(mode);
            Box::pin(async { Ok(()) })
        }
    }

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn execution_mode_for_style_maps_all_four_styles() {
        assert_eq!(execution_mode_for_style("dry-run"), ExecutionMode::DryRun);
        assert_eq!(execution_mode_for_style("guide"), ExecutionMode::Guide);
        assert_eq!(
            execution_mode_for_style("background"),
            ExecutionMode::Standard
        );
        assert_eq!(execution_mode_for_style("drive"), ExecutionMode::Standard);
        assert_eq!(execution_mode_for_style("unknown"), ExecutionMode::Standard);
    }

    #[test]
    fn empty_command_fails_without_calling_host() {
        let rt = test_runtime();
        let host = FakeHost::new();
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let res = execute_surface_command(
            &host,
            rt.handle(),
            "   ",
            None,
            "Notepad",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            false,
        );
        assert!(matches!(
            res,
            CommandOutcome::Failed { title, .. } if title == "Type a command first"
        ));
        let st = host.state.lock().unwrap();
        assert!(st.modes.is_empty());
        assert!(st.commands.is_empty());
    }

    #[test]
    fn stop_flag_calls_host_stop_and_skips_command() {
        let rt = test_runtime();
        let host = FakeHost::new();
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(true));
        let res = execute_surface_command(
            &host,
            rt.handle(),
            "open Notepad",
            None,
            "Notepad",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            false,
        );
        assert!(matches!(res, CommandOutcome::Stopped { title, .. } if title == "Stopped"));
        let st = host.state.lock().unwrap();
        assert_eq!(st.stop_calls, 1);
        assert!(st.commands.is_empty());
    }

    #[test]
    fn preview_and_guide_modes_delegate_to_host_and_preserve_wording() {
        let rt = test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));

        let host_preview = FakeHost::with_outcome(ControlCommandOutcome::Planned);
        let preview = execute_surface_command_with_style(
            &host_preview,
            rt.handle(),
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
        assert!(matches!(
            preview,
            CommandOutcome::Done { title, detail, model_calls: 0 }
                if title == "Preview only" && detail.contains("no clicks or typing sent")
        ));
        {
            let st = host_preview.state.lock().unwrap();
            assert_eq!(st.modes, vec![ExecutionMode::DryRun]);
            assert_eq!(
                st.commands,
                vec![(CommandOrigin::LocalText, "open Notepad".into())]
            );
        }

        let host_guide = FakeHost::with_outcome(ControlCommandOutcome::Planned);
        let guide = execute_surface_command_with_style(
            &host_guide,
            rt.handle(),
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
        assert!(matches!(
            guide,
            CommandOutcome::Done { title, detail, model_calls: 0 }
                if title == "Guide mode" && detail.contains("desktop input disabled")
        ));
        {
            let st = host_guide.state.lock().unwrap();
            assert_eq!(st.modes, vec![ExecutionMode::Guide]);
            assert_eq!(
                st.commands,
                vec![(CommandOrigin::LocalText, "scroll down".into())]
            );
        }
    }

    #[test]
    fn mode_update_failure_refuses_to_dispatch_command() {
        let rt = test_runtime();
        let host = FakeHost::with_mode_error("channel closed");
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let res = execute_surface_command_with_style(
            &host,
            rt.handle(),
            "scroll down",
            None,
            "Chrome",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            false,
            "dry-run",
        );
        assert!(matches!(
            res,
            CommandOutcome::Failed { title, detail }
                if title == "Action failed" && detail.contains("Could not set execution mode")
        ));
        assert!(host.state.lock().unwrap().commands.is_empty());
    }

    #[test]
    fn maps_control_outcomes_and_host_errors() {
        let stop = Arc::new(AtomicBool::new(false));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Ok(ControlCommandOutcome::Completed)
            ),
            CommandOutcome::Done { title, .. } if title == "Done"
        ));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Ok(ControlCommandOutcome::AppliedUnverified)
            ),
            CommandOutcome::Done { title, .. } if title == "Done (unverified)"
        ));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Ok(ControlCommandOutcome::Stopped)
            ),
            CommandOutcome::Stopped { title, .. } if title == "Stopped"
        ));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Ok(ControlCommandOutcome::Cancelled)
            ),
            CommandOutcome::Stopped { title, .. } if title == "Stopped"
        ));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Ok(ControlCommandOutcome::Failed)
            ),
            CommandOutcome::Failed { title, .. } if title == "Action failed"
        ));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Err(HostError::Invalid("blocked".into()))
            ),
            CommandOutcome::Failed { title, detail }
                if title == "Blocked by safety policy" && detail == "blocked"
        ));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Err(HostError::Busy(GrantOwner::Cli))
            ),
            CommandOutcome::Failed { title, .. } if title == "Control busy"
        ));
        assert!(matches!(
            map_control_result(
                "open Notepad",
                "background",
                &stop,
                Err(HostError::Blocked(SessionState::Terminated))
            ),
            CommandOutcome::Stopped { title, .. } if title == "Stopped"
        ));
    }

    #[test]
    fn recovers_from_user_paused_and_terminated_on_new_command() {
        let rt = test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));

        // User-initiated pause (Pause hotkey / manual pause) is recoverable.
        let host_paused = FakeHost {
            state: Mutex::new(FakeHostState {
                status: Some((SessionState::Paused, Some(PauseCause::Operator))),
                next_command_res: Some(Ok(ControlCommandOutcome::Completed)),
                ..Default::default()
            }),
        };
        let out_p = execute_surface_command_with_style(
            &host_paused,
            rt.handle(),
            "open chrome",
            None,
            "Desktop",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            true,
            "background",
        );
        assert!(matches!(out_p, CommandOutcome::Done { title, .. } if title == "Done"));
        {
            let st = host_paused.state.lock().unwrap();
            assert_eq!(st.resume_calls, 1);
            assert_eq!(st.commands.len(), 1);
        }

        // Stop leaves the session Terminated; a new user command resets once.
        let host_term = FakeHost {
            state: Mutex::new(FakeHostState {
                status: Some((SessionState::Terminated, None)),
                next_command_res: Some(Ok(ControlCommandOutcome::Completed)),
                ..Default::default()
            }),
        };
        let out_t = execute_surface_command_with_style(
            &host_term,
            rt.handle(),
            "open chrome",
            None,
            "Desktop",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            true,
            "background",
        );
        assert!(matches!(out_t, CommandOutcome::Done { title, .. } if title == "Done"));
        {
            let st = host_term.state.lock().unwrap();
            assert_eq!(st.reset_calls, 1);
            assert_eq!(st.commands.len(), 1);
        }
    }

    #[test]
    fn safety_pause_is_never_auto_resumed_by_a_new_command() {
        let rt = test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        for cause in [
            PauseCause::PhysicalTakeover,
            PauseCause::ExternalInput,
            PauseCause::MonitorLost,
            PauseCause::NoProgress,
            PauseCause::Review(crate::control::ReviewRejection::FocusChanged),
        ] {
            let host = FakeHost {
                state: Mutex::new(FakeHostState {
                    status: Some((SessionState::Paused, Some(cause))),
                    next_command_res: Some(Ok(ControlCommandOutcome::Completed)),
                    ..Default::default()
                }),
            };
            let out = execute_surface_command_with_style(
                &host,
                rt.handle(),
                "open chrome",
                None,
                "Desktop",
                "Alt+A",
                "Alt+S",
                dir.path(),
                &stop,
                false,
                true,
                "background",
            );
            assert!(
                matches!(out, CommandOutcome::Failed { ref title, ref detail }
                    if title == "Action failed" && detail.contains("paused for safety")),
                "unexpected outcome for {cause:?}: {out:?}"
            );
            let st = host.state.lock().unwrap();
            assert_eq!(st.resume_calls, 0, "must not resume {cause:?}");
            assert!(st.commands.is_empty(), "must not dispatch for {cause:?}");
        }
    }

    #[test]
    fn recovery_failures_are_surfaced_without_dispatch() {
        let rt = test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));

        let host = FakeHost {
            state: Mutex::new(FakeHostState {
                status: Some((SessionState::Paused, Some(PauseCause::Operator))),
                resume_err: Some("monitor offline".into()),
                next_command_res: Some(Ok(ControlCommandOutcome::Completed)),
                ..Default::default()
            }),
        };
        let out = execute_surface_command_with_style(
            &host,
            rt.handle(),
            "open chrome",
            None,
            "Desktop",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            true,
            "background",
        );
        assert!(matches!(out, CommandOutcome::Failed { ref detail, .. }
                if detail.contains("Could not resume session") && detail.contains("monitor offline")));
        assert!(host.state.lock().unwrap().commands.is_empty());

        let host = FakeHost {
            state: Mutex::new(FakeHostState {
                status: Some((SessionState::Terminated, None)),
                reset_err: Some("ipc closed".into()),
                next_command_res: Some(Ok(ControlCommandOutcome::Completed)),
                ..Default::default()
            }),
        };
        let out = execute_surface_command_with_style(
            &host,
            rt.handle(),
            "open chrome",
            None,
            "Desktop",
            "Alt+A",
            "Alt+S",
            dir.path(),
            &stop,
            false,
            true,
            "background",
        );
        assert!(matches!(out, CommandOutcome::Failed { ref detail, .. }
                if detail.contains("Could not reset session") && detail.contains("ipc closed")));
        assert!(host.state.lock().unwrap().commands.is_empty());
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
}
