//! In-process overlay adapter connecting `Owner` directly to the desktop UI.
//!
//! Unlike `overlay::bridge::BridgeOverlay` (which serializes events over stdio
//! pipes for a child runner), [`UiOverlay`] keeps all review prompts, status
//! transitions, cursor cues, and physically attested confirmations in-process.
//!
//! Security boundary: [`UiOverlayBridge`] is handed exclusively to
//! `ui::app::launch_desktop_ui` and is never exposed through `Host`,
//! `ControlHandle`, IPC, MCP, or models. Confirmations require an unforgeable
//! [`PhysicalConfirmToken`] minted only while `control::physical_gate` attests
//! recent physical input, and are checked against the active presentation ID
//! before `OverlayEvent::ConfirmClicked` is delivered to `Owner`.

use std::sync::{Arc, Mutex};

use futures::{future::BoxFuture, stream::BoxStream};
use tokio::sync::mpsc;

use crate::{
    control::physical_gate,
    overlay::{
        HudContext, HudCue, HudCueKind, HudPhase, Overlay, OverlayError, OverlayEvent, PillState,
        PresentationSlot, ReviewAction, ReviewActivation, Scene, TrustedPresentation,
    },
};

/// In-process UI update emitted by `Owner` through [`UiOverlay`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiOverlayEvent {
    ConfirmRequest {
        review_id: u64,
        presentation_id: u64,
        action_summary: String,
        target_app: String,
        target_window: String,
        sensitive: bool,
        ask_action: crate::control::AskAction,
    },
    ConfirmClear {
        presentation_id: u64,
    },
    Status {
        state: String,
        message: String,
    },
    WaitingForUser(bool),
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
    Clear,
}

/// Move-only attestation token bound to one review presentation.
///
/// Only [`UiOverlayBridge::begin_physical_confirm`] can construct this value,
/// and only after `control::physical_gate` confirms recent physical input.
pub struct PhysicalConfirmToken {
    review_id: u64,
    presentation_id: u64,
}

struct UiOverlayState {
    active_trusted: Option<TrustedPresentation>,
    last_state: Option<&'static str>,
}

type OverlayEventRx = mpsc::UnboundedReceiver<Result<OverlayEvent, OverlayError>>;

/// `Overlay` implementation owned by `ControlHandle` / `Owner` for `aries ui`.
#[derive(Clone)]
pub struct UiOverlay {
    slot: PresentationSlot,
    state: Arc<Mutex<UiOverlayState>>,
    to_owner_rx: Arc<Mutex<Option<OverlayEventRx>>>,
    to_ui_tx: mpsc::UnboundedSender<UiOverlayEvent>,
}

/// UI-local counterpart handed exclusively to `ui::app::launch_desktop_ui`.
///
/// Intentionally NOT part of `Host` or `ControlHandle` so remote clients, MCP
/// tools, and model outputs can never mint or send confirmation activations.
#[derive(Clone)]
pub struct UiOverlayBridge {
    state: Arc<Mutex<UiOverlayState>>,
    to_owner_tx: mpsc::UnboundedSender<Result<OverlayEvent, OverlayError>>,
    to_ui_rx: Arc<Mutex<Option<mpsc::UnboundedReceiver<UiOverlayEvent>>>>,
}

impl UiOverlayBridge {
    /// Construct a paired in-process overlay (for `Owner`) and bridge (for UI).
    pub fn new() -> (Arc<UiOverlay>, Self) {
        let (to_owner_tx, to_owner_rx) = mpsc::unbounded_channel();
        let (to_ui_tx, to_ui_rx) = mpsc::unbounded_channel();
        let state = Arc::new(Mutex::new(UiOverlayState {
            active_trusted: None,
            last_state: None,
        }));
        let overlay = Arc::new(UiOverlay {
            slot: PresentationSlot::default(),
            state: state.clone(),
            to_owner_rx: Arc::new(Mutex::new(Some(to_owner_rx))),
            to_ui_tx,
        });
        let bridge = Self {
            state,
            to_owner_tx,
            to_ui_rx: Arc::new(Mutex::new(Some(to_ui_rx))),
        };
        (overlay, bridge)
    }

    /// Take the single receiver for UI updates emitted by `Owner`.
    pub fn take_receiver(&self) -> Option<mpsc::UnboundedReceiver<UiOverlayEvent>> {
        self.to_ui_rx.lock().unwrap().take()
    }

    /// Mint a one-shot physical confirmation token for `(review_id, presentation_id)`.
    ///
    /// Returns `None` if `physical_gate` has not attested recent physical input
    /// or if `(review_id, presentation_id)` does not match the active review card.
    pub fn begin_physical_confirm(
        &self,
        review_id: u64,
        presentation_id: u64,
    ) -> Option<PhysicalConfirmToken> {
        if !physical_gate::is_recent_physical_input(physical_gate::PHYSICAL_INPUT_WINDOW_MS) {
            return None;
        }
        if !self.matches_active_review(review_id, presentation_id) {
            return None;
        }
        Some(PhysicalConfirmToken {
            review_id,
            presentation_id,
        })
    }

    /// Consume a [`PhysicalConfirmToken`] and deliver `OverlayEvent::ConfirmClicked`
    /// to `Owner` only if its `(review_id, presentation_id)` is still active.
    pub fn confirm_with_token(&self, token: PhysicalConfirmToken) -> bool {
        if !self.matches_active_review(token.review_id, token.presentation_id) {
            return false;
        }
        self.to_owner_tx
            .send(Ok(OverlayEvent::ConfirmClicked(ReviewActivation {
                review_id: token.review_id,
                presentation_id: token.presentation_id,
                verified_origin: true,
            })))
            .is_ok()
    }

    /// Immediately attest recent physical input and confirm the active review.
    pub fn confirm_if_physical(&self, review_id: u64, presentation_id: u64) -> bool {
        let Some(token) = self.begin_physical_confirm(review_id, presentation_id) else {
            return false;
        };
        self.confirm_with_token(token)
    }

    /// Cancel a pending review prompt.
    pub fn cancel_review(&self, review_id: u64) {
        let _ = self
            .to_owner_tx
            .send(Ok(OverlayEvent::CancelClicked(review_id)));
    }

    /// Request an immediate stop through `Owner`.
    pub fn stop(&self) {
        let _ = self.to_owner_tx.send(Ok(OverlayEvent::StopClicked));
    }

    /// Request resume after a pause through `Owner`.
    pub fn resume(&self) {
        let _ = self.to_owner_tx.send(Ok(OverlayEvent::ResumeClicked));
    }

    fn matches_active_review(&self, review_id: u64, presentation_id: u64) -> bool {
        let guard = self.state.lock().unwrap();
        matches!(
            guard.active_trusted.as_ref(),
            Some(TrustedPresentation::DesktopReview { prompt, .. })
                if prompt.review_id == review_id && prompt.presentation_id == presentation_id
        )
    }
}

impl UiOverlay {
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
            let _ = self.to_ui_tx.send(UiOverlayEvent::Status {
                state: key.into(),
                message: msg.into(),
            });
        }
    }

    /// Forward voice lifecycle status transitions (`"transcribing"`, `"speaking"`,
    /// `"error"`, etc.) without dropping them or mapping them to `"ready"`.
    pub fn emit_voice_status(&self, state: &str, message: &str) {
        let (key, default_msg, force): (Option<&'static str>, &str, bool) = match state {
            "transcribing" => (Some("transcribing"), "Transcribing…", false),
            "speaking" => (Some("speaking"), "Speaking…", false),
            "error" => (Some("error"), "Voice error", true),
            "listening" => (Some("listening"), "Listening", false),
            "ready" => (Some("ready"), "Ready", false),
            _ => (None, "", true),
        };
        let mut guard = self.state.lock().unwrap();
        if !force && key.is_some() && guard.last_state == key {
            return;
        }
        guard.last_state = key;
        drop(guard);
        let msg = if message.trim().is_empty() {
            default_msg
        } else {
            message
        };
        let _ = self.to_ui_tx.send(UiOverlayEvent::Status {
            state: state.into(),
            message: msg.into(),
        });
    }
}

impl Overlay for UiOverlay {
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
        let TrustedPresentation::DesktopReview {
            prompt, ask_action, ..
        } = &card;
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
            ReviewAction::Text { .. } | ReviewAction::Paste { .. }
        ) && summary.to_ascii_lowercase().contains("password");
        let ask_action = *ask_action;

        {
            let mut guard = self.state.lock().unwrap();
            guard.active_trusted = Some(card);
        }
        self.emit_status_if_changed(&scene.pill);
        let _ = self.to_ui_tx.send(UiOverlayEvent::ConfirmRequest {
            review_id,
            presentation_id,
            action_summary: summary,
            target_app,
            target_window,
            sensitive,
            ask_action,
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
            let _ = self
                .to_ui_tx
                .send(UiOverlayEvent::ConfirmClear { presentation_id });
        }
        Box::pin(async { Ok(()) })
    }

    fn present(&self, scene: Scene) -> BoxFuture<'_, Result<(), OverlayError>> {
        if !matches!(scene.pill, PillState::Reviewing(_)) {
            let cleared = {
                let mut guard = self.state.lock().unwrap();
                guard.active_trusted.take().map(|c| c.presentation_id())
            };
            if let Some(presentation_id) = cleared {
                let _ = self
                    .to_ui_tx
                    .send(UiOverlayEvent::ConfirmClear { presentation_id });
            }
        }
        self.emit_status_if_changed(&scene.pill);
        if !matches!(scene.pill, PillState::Running | PillState::Reviewing(_)) {
            let _ = self.to_ui_tx.send(UiOverlayEvent::Cursor {
                visible: false,
                x: 0,
                y: 0,
                click: false,
            });
        }
        if scene.shapes.is_empty() && matches!(scene.pill, PillState::Ready | PillState::Terminated)
        {
            let _ = self.to_ui_tx.send(UiOverlayEvent::Clear);
        }
        Box::pin(async { Ok(()) })
    }

    fn feedback(&self, cue: HudCue) {
        let event = match cue.kind {
            HudCueKind::Phase(HudPhase::Thinking) => {
                // Forget the last state so the next status update is emitted even if unchanged.
                self.state.lock().unwrap().last_state = None;
                UiOverlayEvent::Status {
                    state: "planning".into(),
                    message: "Thinking…".into(),
                }
            }
            HudCueKind::Pointer { at: (x, y) } => UiOverlayEvent::Cursor {
                visible: true,
                x,
                y,
                click: false,
            },
            HudCueKind::Click { at: (x, y) } => UiOverlayEvent::Cursor {
                visible: true,
                x,
                y,
                click: true,
            },
            HudCueKind::Target(target) => UiOverlayEvent::Cursor {
                visible: true,
                x: target.point.0,
                y: target.point.1,
                click: false,
            },
            HudCueKind::Drag { to: (x, y), .. } => UiOverlayEvent::Cursor {
                visible: true,
                x,
                y,
                click: false,
            },
            HudCueKind::Partial(text) => UiOverlayEvent::Reply {
                text,
                is_final: false,
            },
            HudCueKind::ActionFinished => UiOverlayEvent::Cursor {
                visible: false,
                x: 0,
                y: 0,
                click: false,
            },
            HudCueKind::Phase(_) | HudCueKind::Shortcut(_) => return,
        };
        let _ = self.to_ui_tx.send(event);
    }

    fn set_waiting_for_user(&self, waiting: bool) {
        let _ = self.to_ui_tx.send(UiOverlayEvent::WaitingForUser(waiting));
    }

    fn set_voice_status(&self, state: &str, message: &str) {
        self.emit_voice_status(state, message);
    }

    fn events(&self) -> BoxStream<'static, Result<OverlayEvent, OverlayError>> {
        let Some(rx) = self.to_owner_rx.lock().unwrap().take() else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::Rect;
    use crate::overlay::{ReviewDetails, ReviewPrompt};
    use futures::StreamExt;
    use tokio::time::Instant;

    fn sample_card(review_id: u64, presentation_id: u64) -> TrustedPresentation {
        TrustedPresentation::DesktopReview {
            prompt: ReviewPrompt {
                review_id,
                presentation_id,
                details: ReviewDetails::from_summary("Click Send"),
                deadline: Instant::now() + std::time::Duration::from_secs(30),
            },
            preview: None,
            ask_action: crate::control::AskAction::default(),
        }
    }

    #[tokio::test]
    async fn confirm_token_rejects_mismatched_or_cleared_presentation() {
        let (overlay, bridge) = UiOverlayBridge::new();
        let mut owner_rx = overlay.events();
        let mut ui_rx = bridge.take_receiver().unwrap();
        let scene = Scene {
            revision: 1,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
            },
            shapes: vec![],
            pill: PillState::Ready,
        };
        overlay
            .present_trusted(scene, HudContext::default(), sample_card(7, 11))
            .await
            .unwrap();
        let req = ui_rx.try_recv().unwrap();
        assert!(matches!(req, UiOverlayEvent::Status { .. }));
        let req = ui_rx.try_recv().unwrap();
        assert!(matches!(
            req,
            UiOverlayEvent::ConfirmRequest {
                review_id: 7,
                presentation_id: 11,
                ..
            }
        ));

        // Direct construction of PhysicalConfirmToken is impossible outside this module;
        // mismatched IDs are rejected even when constructing a token internally.
        assert!(!bridge.confirm_with_token(PhysicalConfirmToken {
            review_id: 7,
            presentation_id: 99,
        }));
        assert!(bridge.confirm_with_token(PhysicalConfirmToken {
            review_id: 7,
            presentation_id: 11,
        }));
        assert_eq!(
            owner_rx.next().await.unwrap().unwrap(),
            OverlayEvent::ConfirmClicked(ReviewActivation {
                review_id: 7,
                presentation_id: 11,
                verified_origin: true,
            })
        );

        overlay.clear_trusted(11).await.unwrap();
        assert!(!bridge.confirm_with_token(PhysicalConfirmToken {
            review_id: 7,
            presentation_id: 11,
        }));
    }

    #[tokio::test]
    async fn stop_and_cancel_reach_owner_stream() {
        let (overlay, bridge) = UiOverlayBridge::new();
        let mut owner_rx = overlay.events();
        bridge.cancel_review(4);
        bridge.stop();
        assert_eq!(
            owner_rx.next().await.unwrap().unwrap(),
            OverlayEvent::CancelClicked(4)
        );
        assert_eq!(
            owner_rx.next().await.unwrap().unwrap(),
            OverlayEvent::StopClicked
        );
    }

    #[test]
    fn voice_statuses_forward_without_mapping_to_ready() {
        let (overlay, bridge) = UiOverlayBridge::new();
        let mut ui_rx = bridge.take_receiver().unwrap();
        overlay.emit_voice_status("transcribing", "");
        overlay.emit_voice_status("speaking", "");
        overlay.emit_voice_status("error", "Mic disconnected");
        overlay.emit_voice_status("error", "STT unreachable");
        assert_eq!(
            ui_rx.try_recv().unwrap(),
            UiOverlayEvent::Status {
                state: "transcribing".into(),
                message: "Transcribing…".into(),
            }
        );
        assert_eq!(
            ui_rx.try_recv().unwrap(),
            UiOverlayEvent::Status {
                state: "speaking".into(),
                message: "Speaking…".into(),
            }
        );
        assert_eq!(
            ui_rx.try_recv().unwrap(),
            UiOverlayEvent::Status {
                state: "error".into(),
                message: "Mic disconnected".into(),
            }
        );
        assert_eq!(
            ui_rx.try_recv().unwrap(),
            UiOverlayEvent::Status {
                state: "error".into(),
                message: "STT unreachable".into(),
            }
        );
    }
}
