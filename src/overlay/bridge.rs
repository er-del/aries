//! Stdio JSON bridge overlay used when `aries.exe ui` spawns a headless
//! child runner (`ARIES_UI_BRIDGE=1`).
//!
//! Child -> Parent messages are single-line JSON prefixed with `IPC_PREFIX` on
//! stdout so plain output lines remain distinguishable.
//! Parent -> Child messages arrive as single-line JSON on stdin (handled in
//! `src/interactive.rs`) and are forwarded into [`BridgeOverlay::push_event`].

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use futures::{future::BoxFuture, stream::BoxStream};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::{
    HudContext, HudCue, HudCueKind, HudPhase, Overlay, OverlayError, OverlayEvent, PillState,
    PresentationSlot, Scene, TrustedPresentation,
};

/// Line prefix distinguishing structured IPC frames on child stdout.
pub const IPC_PREFIX: &str = "__ARIES_IPC__ ";

/// Environment variable set by `aries.exe ui` when spawning its child runner.
pub const UI_BRIDGE_ENV: &str = "ARIES_UI_BRIDGE";

/// Environment variable carrying the parent `aries.exe ui` PID for cross-process
/// own-window protection.
pub const PARENT_PID_ENV: &str = "ARIES_PARENT_PID";

/// Message emitted from child runner (`aries.exe run`) to parent UI (`aries.exe ui`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeEvent {
    ConfirmRequest {
        review_id: u64,
        presentation_id: u64,
        action_summary: String,
        target_app: String,
        target_window: String,
        sensitive: bool,
    },
    ConfirmClear {
        presentation_id: u64,
    },
    Status {
        state: String,
        message: String,
    },
    Cursor {
        visible: bool,
        x: i32,
        y: i32,
        click: bool,
    },
    Reply {
        text: String,
        is_final: bool,
    },
    TaskDone {
        ok: bool,
        message: String,
    },
}

/// Message sent from parent UI (`aries.exe ui`) to child runner (`aries.exe run`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeCommand {
    ConfirmResponse {
        review_id: u64,
        presentation_id: u64,
        allow: bool,
        verified_physical: bool,
    },
    Stop,
    Pause,
    Resume,
    InterruptSettings {
        mouse_pauses: bool,
        keyboard_pauses: bool,
    },
    /// Toggle microphone audio streaming without shutting down the long-lived runner.
    SetMicEnabled {
        enabled: bool,
    },
    /// Pause the running action on mid-task speech barge-in so the correction runs in the same session.
    BargeInPause {
        reason: String,
    },
    /// Sync the user-selected execution mode (`"dry-run"` | `"background"` | `"drive"` | `"guide"`)
    /// and locally authorized permission mode from the parent UI's private stdio pipe.
    SetExecutionMode {
        mode: String,
        full_mode: bool,
    },
    Quit,
}

/// Return true when this process was launched with `ARIES_UI_BRIDGE=1`.
pub fn is_ui_bridge_enabled() -> bool {
    std::env::var(UI_BRIDGE_ENV).ok().as_deref() == Some("1")
}

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static PIPE_BROKEN: AtomicBool = AtomicBool::new(false);
static MALFORMED_EVENTS: AtomicU64 = AtomicU64::new(0);

/// Write one framed [`BridgeEvent`] line to `writer` and flush immediately.
pub fn write_event_to(writer: &mut impl Write, event: &BridgeEvent) -> io::Result<()> {
    let json =
        serde_json::to_string(event).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    writeln!(writer, "{IPC_PREFIX}{json}")?;
    writer.flush()
}

/// Returns `true` after `emit_event` has observed a broken pipe or write error.
pub fn is_pipe_broken() -> bool {
    PIPE_BROKEN.load(Ordering::Acquire)
}

/// Count of malformed `__ARIES_IPC__ ` lines seen by [`parse_event_line_tracked`].
pub fn malformed_event_count() -> u64 {
    MALFORMED_EVENTS.load(Ordering::Relaxed)
}

/// Parse one line from child stdout, distinguishing plain text (`Ok(None)`),
/// valid bridge frames (`Ok(Some(_))`), and malformed prefixed JSON (`Err`).
pub fn parse_event_line_tracked(line: &str) -> Result<Option<BridgeEvent>, String> {
    let Some(payload) = line.strip_prefix(IPC_PREFIX) else {
        return Ok(None);
    };
    match serde_json::from_str::<BridgeEvent>(payload) {
        Ok(ev) => Ok(Some(ev)),
        Err(err) => {
            MALFORMED_EVENTS.fetch_add(1, Ordering::Relaxed);
            Err(err.to_string())
        }
    }
}

/// Returns whether parent should send `BridgeCommand::Stop` before `Quit`.
/// Once the child has already emitted `TaskDone`, sending `Stop` is redundant.
pub fn should_send_stop_after_task_done(task_done_received: bool) -> bool {
    !task_done_received
}

/// Emits `BridgeEvent::TaskDone` at most once per child session.
/// Returns `true` when this call emitted the event.
pub fn emit_task_done_once(sent: &mut bool, ok: bool, message: String) -> bool {
    if *sent {
        return false;
    }
    *sent = true;
    emit_event(&BridgeEvent::TaskDone { ok, message });
    true
}

/// Write one framed [`BridgeEvent`] line to stdout and flush immediately.
/// Returns `false` if the pipe is closed/broken (setting [`is_pipe_broken`]).
pub fn emit_event(event: &BridgeEvent) -> bool {
    if is_pipe_broken() {
        return false;
    }
    let mut out = io::stdout().lock();
    match write_event_to(&mut out, event) {
        Ok(()) => true,
        Err(err) => {
            PIPE_BROKEN.store(true, Ordering::Release);
            if err.kind() != io::ErrorKind::BrokenPipe {
                tracing::warn!(target: "aries::bridge", error = %err, "bridge_emit_failed");
            }
            false
        }
    }
}

/// Parse one line from child stdout as a [`BridgeEvent`], if prefixed.
pub fn parse_event_line(line: &str) -> Option<BridgeEvent> {
    let payload = line.strip_prefix(IPC_PREFIX)?;
    serde_json::from_str(payload).ok()
}

/// Parse one line from parent stdin as a [`BridgeCommand`].
pub fn parse_command_line(line: &str) -> Option<BridgeCommand> {
    serde_json::from_str(line.trim()).ok()
}

struct BridgeState {
    active_trusted: Option<TrustedPresentation>,
    last_state: Option<&'static str>,
}

type OverlayEventRx = mpsc::UnboundedReceiver<Result<OverlayEvent, OverlayError>>;

/// Interactive overlay adapter that forwards confirmations, status changes,
/// and cursor cues over stdout/stdin to `aries.exe ui`'s real windows.
#[derive(Clone)]
pub struct BridgeOverlay {
    slot: PresentationSlot,
    state: Arc<Mutex<BridgeState>>,
    tx: mpsc::UnboundedSender<Result<OverlayEvent, OverlayError>>,
    rx: Arc<Mutex<Option<OverlayEventRx>>>,
}

impl Default for BridgeOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl BridgeOverlay {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            slot: PresentationSlot::default(),
            state: Arc::new(Mutex::new(BridgeState {
                active_trusted: None,
                last_state: None,
            })),
            tx,
            rx: Arc::new(Mutex::new(Some(rx))),
        }
    }

    /// Inject a verified parent-UI event into the child control loop.
    pub fn push_event(&self, event: OverlayEvent) {
        let _ = self.tx.send(Ok(event));
    }

    fn emit_status_if_changed(&self, pill: &PillState) {
        let (key, msg) = match pill {
            PillState::Ready => ("ready", "Ready"),
            PillState::Listening => ("listening", "Listening"),
            PillState::Running => ("acting", "Working on task…"),
            PillState::Paused => ("paused", "Paused"),
            PillState::Editing => ("planning", "Editing"),
            PillState::Reviewing(_) => ("confirm", "Waiting for your confirmation"),
            PillState::Terminated => ("stopped", "Stopped"),
        };
        let mut guard = self.state.lock().unwrap();
        if guard.last_state != Some(key) {
            guard.last_state = Some(key);
            drop(guard);
            emit_event(&BridgeEvent::Status {
                state: key.into(),
                message: msg.into(),
            });
        }
    }
}

impl Overlay for BridgeOverlay {
    fn presentation_slot(&self) -> &PresentationSlot {
        &self.slot
    }

    fn active_trusted(&self) -> Option<TrustedPresentation> {
        self.state.lock().unwrap().active_trusted.clone()
    }

    fn supports_confirmation(&self) -> bool {
        true
    }

    fn is_visible_surface(&self) -> bool {
        true
    }

    fn present_trusted(
        &self,
        scene: Scene,
        _context: HudContext,
        card: TrustedPresentation,
    ) -> BoxFuture<'_, Result<(), OverlayError>> {
        let TrustedPresentation::DesktopReview { prompt, .. } = &card;
        let summary = prompt.details.fallback_summary();
        let target_app = prompt
            .details
            .application
            .clone()
            .unwrap_or_else(|| "Active window".into());
        let target_window = prompt
            .details
            .target
            .clone()
            .unwrap_or_else(|| target_app.clone());
        let review_id = prompt.review_id;
        let presentation_id = prompt.presentation_id;
        let sensitive = matches!(
            prompt.details.action,
            super::ReviewAction::Text { .. } | super::ReviewAction::Paste { .. }
        ) && summary.to_ascii_lowercase().contains("password");

        {
            let mut guard = self.state.lock().unwrap();
            guard.active_trusted = Some(card);
        }
        self.emit_status_if_changed(&scene.pill);
        emit_event(&BridgeEvent::ConfirmRequest {
            review_id,
            presentation_id,
            action_summary: summary,
            target_app,
            target_window,
            sensitive,
        });
        Box::pin(async { Ok(()) })
    }

    fn clear_trusted(&self, presentation_id: u64) -> BoxFuture<'_, Result<(), OverlayError>> {
        let mut guard = self.state.lock().unwrap();
        let cleared = guard
            .active_trusted
            .as_ref()
            .is_some_and(|c| c.presentation_id() == presentation_id);
        if cleared {
            guard.active_trusted = None;
        }
        drop(guard);
        if cleared {
            emit_event(&BridgeEvent::ConfirmClear { presentation_id });
        }
        Box::pin(async { Ok(()) })
    }

    fn present(&self, scene: Scene) -> BoxFuture<'_, Result<(), OverlayError>> {
        if !matches!(scene.pill, PillState::Reviewing(_)) {
            let cleared = {
                let mut guard = self.state.lock().unwrap();
                guard.active_trusted.take().map(|c| c.presentation_id())
            };
            if let Some(pid) = cleared {
                emit_event(&BridgeEvent::ConfirmClear {
                    presentation_id: pid,
                });
            }
        }
        if matches!(
            scene.pill,
            PillState::Paused | PillState::Terminated | PillState::Ready
        ) {
            emit_event(&BridgeEvent::Cursor {
                visible: false,
                x: 0,
                y: 0,
                click: false,
            });
        }
        self.emit_status_if_changed(&scene.pill);
        Box::pin(async { Ok(()) })
    }

    fn feedback(&self, cue: HudCue) {
        match cue.kind {
            HudCueKind::Phase(HudPhase::Thinking) => {
                // Forget the last state so the next one is sent even if unchanged.
                self.state.lock().unwrap().last_state = None;
                emit_event(&BridgeEvent::Status {
                    state: "planning".into(),
                    message: "Thinking…".into(),
                });
            }
            HudCueKind::Pointer { at: (x, y) } => {
                emit_event(&BridgeEvent::Cursor {
                    visible: true,
                    x,
                    y,
                    click: false,
                });
            }
            HudCueKind::Target(target) => {
                emit_event(&BridgeEvent::Cursor {
                    visible: true,
                    x: target.point.0,
                    y: target.point.1,
                    click: false,
                });
            }
            HudCueKind::Click { at: (x, y) } => {
                emit_event(&BridgeEvent::Cursor {
                    visible: true,
                    x,
                    y,
                    click: true,
                });
            }
            HudCueKind::Drag { to: (x, y), .. } => {
                emit_event(&BridgeEvent::Cursor {
                    visible: true,
                    x,
                    y,
                    click: false,
                });
            }
            HudCueKind::ActionFinished => {
                emit_event(&BridgeEvent::Cursor {
                    visible: false,
                    x: 0,
                    y: 0,
                    click: false,
                });
            }
            _ => {}
        }
    }

    fn set_waiting_for_user(&self, waiting: bool) {
        if waiting {
            emit_event(&BridgeEvent::Status {
                state: "waiting".into(),
                message: "Waiting for you".into(),
            });
        } else {
            emit_event(&BridgeEvent::Status {
                state: "acting".into(),
                message: "Continuing…".into(),
            });
        }
    }

    fn events(&self) -> BoxStream<'static, Result<OverlayEvent, OverlayError>> {
        let Some(rx) = self.rx.lock().unwrap().take() else {
            return Box::pin(futures::stream::pending());
        };
        Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|ev| (ev, rx))
        }))
    }

    fn hide_for_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        Box::pin(async { Ok(()) })
    }

    fn restore_after_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Lightweight overlay used during direct CLI `aries run` sessions so the
/// user's custom Aries cursor (`assets/ui/cursor/*.svg`, rendered by
/// `ui::cursor_win32`) glides and clicks visually on every desktop action
/// without enabling legacy DeskDive HUD chrome.
#[derive(Clone, Default)]
pub struct CursorOnlyOverlay(PresentationSlot);

impl CursorOnlyOverlay {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Overlay for CursorOnlyOverlay {
    fn presentation_slot(&self) -> &PresentationSlot {
        &self.0
    }

    fn present(&self, scene: Scene) -> BoxFuture<'_, Result<(), OverlayError>> {
        if matches!(
            scene.pill,
            PillState::Paused | PillState::Terminated | PillState::Ready
        ) {
            super::hud_snapshot::set_aries_cursor(None);
            super::hud_snapshot::set_action_highlight(None);
        }
        Box::pin(async { Ok(()) })
    }

    fn feedback(&self, cue: HudCue) {
        match cue.kind {
            HudCueKind::Pointer { at: (x, y) } => {
                super::hud_snapshot::set_aries_cursor(Some(
                    super::hud_snapshot::AriesCursorSnapshot {
                        x,
                        y,
                        clicking: false,
                        typing: false,
                        scale_factor: 1.0,
                    },
                ));
            }
            HudCueKind::Target(target) => {
                super::hud_snapshot::set_aries_cursor(Some(
                    super::hud_snapshot::AriesCursorSnapshot {
                        x: target.point.0,
                        y: target.point.1,
                        clicking: false,
                        typing: false,
                        scale_factor: 1.0,
                    },
                ));
                if let Some(rect) = target.bounds {
                    super::hud_snapshot::set_action_highlight(Some(
                        super::hud_snapshot::ActionHighlight {
                            rect,
                            guide_only: false,
                        },
                    ));
                }
            }
            HudCueKind::Click { at: (x, y) } => {
                super::hud_snapshot::set_aries_cursor(Some(
                    super::hud_snapshot::AriesCursorSnapshot {
                        x,
                        y,
                        clicking: true,
                        typing: false,
                        scale_factor: 1.0,
                    },
                ));
            }
            HudCueKind::Drag { to: (x, y), .. } => {
                super::hud_snapshot::set_aries_cursor(Some(
                    super::hud_snapshot::AriesCursorSnapshot {
                        x,
                        y,
                        clicking: false,
                        typing: false,
                        scale_factor: 1.0,
                    },
                ));
            }
            HudCueKind::ActionFinished => {
                super::hud_snapshot::set_aries_cursor(None);
                super::hud_snapshot::set_action_highlight(None);
            }
            _ => {}
        }
    }

    fn set_waiting_for_user(&self, waiting: bool) {
        if waiting {
            eprintln!("Waiting for you");
        }
    }

    fn events(&self) -> BoxStream<'static, Result<OverlayEvent, OverlayError>> {
        Box::pin(futures::stream::pending())
    }

    fn hide_for_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        Box::pin(async { Ok(()) })
    }

    fn restore_after_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        Box::pin(async { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_bridge_events_and_commands() {
        let ev = BridgeEvent::ConfirmRequest {
            review_id: 7,
            presentation_id: 11,
            action_summary: "Click Delete".into(),
            target_app: "Notepad".into(),
            target_window: "Untitled".into(),
            sensitive: false,
        };
        let line = format!("{IPC_PREFIX}{}", serde_json::to_string(&ev).unwrap());
        assert_eq!(parse_event_line(&line), Some(ev));
        assert_eq!(parse_event_line("plain log line"), None);

        let cmd = BridgeCommand::ConfirmResponse {
            review_id: 7,
            presentation_id: 11,
            allow: true,
            verified_physical: true,
        };
        let cmd_json = serde_json::to_string(&cmd).unwrap();
        assert_eq!(parse_command_line(&cmd_json), Some(cmd));
        assert_eq!(
            parse_command_line(r#"{"type":"stop"}"#),
            Some(BridgeCommand::Stop)
        );
        assert_eq!(
            parse_command_line(r#"{"type":"pause"}"#),
            Some(BridgeCommand::Pause)
        );
        assert_eq!(
            parse_command_line(r#"{"type":"resume"}"#),
            Some(BridgeCommand::Resume)
        );
        assert_eq!(
            parse_command_line(r#"{"type":"quit"}"#),
            Some(BridgeCommand::Quit)
        );
    }

    #[test]
    fn bridge_overlay_supports_confirmation_and_forwards_events() {
        use futures::StreamExt;
        let overlay = BridgeOverlay::new();
        assert!(overlay.supports_confirmation());
        assert!(overlay.is_visible_surface());
        let mut stream = overlay.events();
        overlay.push_event(OverlayEvent::StopClicked);
        overlay.push_event(OverlayEvent::ConfirmClicked(
            super::super::ReviewActivation {
                review_id: 3,
                presentation_id: 9,
                verified_origin: true,
            },
        ));
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async move {
            let first = stream.next().await.unwrap().unwrap();
            let second = stream.next().await.unwrap().unwrap();
            assert_eq!(first, OverlayEvent::StopClicked);
            assert!(matches!(second, OverlayEvent::ConfirmClicked(a) if a.verified_origin));
        });
    }

    #[test]
    fn write_event_propagates_broken_pipe() {
        struct BrokenPipeWriter;
        impl Write for BrokenPipeWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut w = BrokenPipeWriter;
        let err = write_event_to(
            &mut w,
            &BridgeEvent::Status {
                state: "ready".into(),
                message: "Ready".into(),
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn parse_event_line_tracked_counts_malformed_frames() {
        let before = malformed_event_count();
        assert_eq!(parse_event_line_tracked("normal stdout line"), Ok(None));
        let valid = format!(
            "{IPC_PREFIX}{}",
            serde_json::to_string(&BridgeEvent::TaskDone {
                ok: true,
                message: "done".into(),
            })
            .unwrap()
        );
        assert!(matches!(
            parse_event_line_tracked(&valid),
            Ok(Some(BridgeEvent::TaskDone { ok: true, .. }))
        ));
        assert!(parse_event_line_tracked(&format!("{IPC_PREFIX}{{bad-json")).is_err());
        assert_eq!(malformed_event_count(), before + 1);
    }

    #[test]
    fn task_done_exit_and_once_guard() {
        assert!(!should_send_stop_after_task_done(true));
        assert!(should_send_stop_after_task_done(false));

        let mut sent = false;
        assert!(emit_task_done_once(&mut sent, true, "ok".into()));
        assert!(sent);
        assert!(!emit_task_done_once(&mut sent, true, "duplicate".into()));
    }
}
