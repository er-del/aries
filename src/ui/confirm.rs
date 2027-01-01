//! Confirmation prompt controller (Ask mode) enforcing Phase 5 safety rules:
//! - Shows real action, target app/window, risk category, and requester.
//! - Sensitive text is always hidden (`••••`).
//! - Password-field typing stays strictly refused in Ask mode.
//! - Focus starts on Deny; Esc denies; timeout denies.
//! - Only real physical keyboard or mouse input may allow.
//! - If target changes before approval is consumed, invalidate and ask again.

use crate::control::permission::{ActionSource, RiskCategory};

/// Where an approval/denial click or keypress originated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmationInputOrigin {
    PhysicalKeyboard,
    PhysicalMouse,
    ExternalInjected,
    Synthetic,
    UiAutomation,
}

impl ConfirmationInputOrigin {
    pub fn is_physical(self) -> bool {
        matches!(self, Self::PhysicalKeyboard | Self::PhysicalMouse)
    }
}

/// Compute a non-reversible 64-bit FNV-1a hash for payload binding without storing plaintext.
pub fn hash_payload(payload: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in payload.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Identifies the exact process, window, element, and payload bound to a pending confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetFingerprint {
    pub app: String,
    pub window_title: String,
    pub window_id: u64,
    pub process_id: Option<u32>,
    pub element_id: Option<String>,
    pub payload_hash: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalError {
    PasswordRefusedInAskMode,
    InjectedOrAutomatedInputRejected,
    TimedOut,
    AlreadyResolved,
    TargetChanged,
}

impl ApprovalError {
    pub fn plain_message(&self) -> &'static str {
        match self {
            Self::PasswordRefusedInAskMode => {
                "Ask mode strictly refuses typing into password fields. Enter it yourself."
            }
            Self::InjectedOrAutomatedInputRejected => {
                "Approval refused: only real physical keyboard or mouse input is accepted."
            }
            Self::TimedOut => "Confirmation timed out and was denied automatically.",
            Self::AlreadyResolved => "This confirmation request is no longer active.",
            Self::TargetChanged => {
                "The target window changed before approval was used. Please review and confirm again."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmationOutcome {
    Pending,
    ApprovedOnce,
    Denied,
    TimedOut,
}

#[derive(Clone, Debug)]
pub struct ConfirmationController {
    pub action_summary: String,
    pub target: TargetFingerprint,
    pub category: RiskCategory,
    pub source: ActionSource,
    pub has_sensitive_text: bool,
    pub password_refused: bool,
    pub remaining_seconds: u32,
    pub outcome: ConfirmationOutcome,
}

impl ConfirmationController {
    pub const DEFAULT_TIMEOUT_SECS: u32 = 30;

    pub fn new(
        action_summary: impl Into<String>,
        target: TargetFingerprint,
        category: RiskCategory,
        source: ActionSource,
        has_sensitive_text: bool,
        password_refused: bool,
    ) -> Self {
        Self {
            action_summary: action_summary.into(),
            target,
            category,
            source,
            has_sensitive_text: has_sensitive_text || password_refused,
            password_refused,
            remaining_seconds: Self::DEFAULT_TIMEOUT_SECS,
            outcome: ConfirmationOutcome::Pending,
        }
    }

    pub fn source_label(&self) -> &'static str {
        match self.source {
            ActionSource::Operator => "me",
            ActionSource::Memory => "memory",
            ActionSource::Instant => "instant",
            ActionSource::Mcp => "MCP",
            ActionSource::Model => "model",
        }
    }

    /// Advance countdown by 1 second. Reaching 0 denies automatically.
    pub fn tick_second(&mut self) -> ConfirmationOutcome {
        if self.outcome != ConfirmationOutcome::Pending {
            return self.outcome;
        }
        if self.remaining_seconds <= 1 {
            self.remaining_seconds = 0;
            self.outcome = ConfirmationOutcome::TimedOut;
        } else {
            self.remaining_seconds -= 1;
        }
        self.outcome
    }

    /// Pressing Esc always denies.
    pub fn deny_via_escape(&mut self) {
        if self.outcome == ConfirmationOutcome::Pending {
            self.outcome = ConfirmationOutcome::Denied;
        }
    }

    /// Attempt to approve once. Strictly requires physical input, non-password target,
    /// active timeout, and matching current target fingerprint.
    pub fn try_allow_once(
        &mut self,
        origin: ConfirmationInputOrigin,
        current_target: &TargetFingerprint,
    ) -> Result<(), ApprovalError> {
        if self.password_refused {
            return Err(ApprovalError::PasswordRefusedInAskMode);
        }
        if self.outcome == ConfirmationOutcome::TimedOut || self.remaining_seconds == 0 {
            self.outcome = ConfirmationOutcome::TimedOut;
            return Err(ApprovalError::TimedOut);
        }
        if self.outcome != ConfirmationOutcome::Pending {
            return Err(ApprovalError::AlreadyResolved);
        }
        if !origin.is_physical() {
            return Err(ApprovalError::InjectedOrAutomatedInputRejected);
        }
        if current_target != &self.target {
            self.outcome = ConfirmationOutcome::Denied;
            return Err(ApprovalError::TargetChanged);
        }
        self.outcome = ConfirmationOutcome::ApprovedOnce;
        Ok(())
    }

    /// Attempt to approve once using the live Win32 `WH_KEYBOARD_LL`/`WH_MOUSE_LL`
    /// physical-input attestation gate. Refuses injected clicks, synthetic keys,
    /// and UI Automation invocation from any process.
    pub fn try_allow_once_with_physical_gate(
        &mut self,
        current_target: &TargetFingerprint,
    ) -> Result<(), ApprovalError> {
        let origin = if crate::control::physical_gate::is_recent_physical_input(
            crate::control::physical_gate::PHYSICAL_INPUT_WINDOW_MS,
        ) {
            ConfirmationInputOrigin::PhysicalMouse
        } else {
            ConfirmationInputOrigin::ExternalInjected
        };
        self.try_allow_once(origin, current_target)
    }

    /// Consume a previously granted one-time approval, re-verifying target identity.
    pub fn consume_approval(
        &mut self,
        current_target: &TargetFingerprint,
    ) -> Result<(), ApprovalError> {
        if self.outcome != ConfirmationOutcome::ApprovedOnce {
            return Err(ApprovalError::AlreadyResolved);
        }
        if current_target != &self.target {
            self.outcome = ConfirmationOutcome::Denied;
            return Err(ApprovalError::TargetChanged);
        }
        self.outcome = ConfirmationOutcome::Denied; // one-shot: cannot be replayed
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: u64, title: &str) -> TargetFingerprint {
        TargetFingerprint {
            app: "Outlook.exe".into(),
            window_title: title.into(),
            window_id: id,
            process_id: None,
            element_id: None,
            payload_hash: None,
        }
    }

    fn pending() -> ConfirmationController {
        ConfirmationController::new(
            "Send invoice email",
            target(10, "Compose"),
            RiskCategory::Sending,
            ActionSource::Model,
            false,
            false,
        )
    }

    #[test]
    fn rejects_injected_synthetic_and_uia_approvals() {
        let mut c = pending();
        let t = target(10, "Compose");
        for origin in [
            ConfirmationInputOrigin::ExternalInjected,
            ConfirmationInputOrigin::Synthetic,
            ConfirmationInputOrigin::UiAutomation,
        ] {
            assert_eq!(
                c.try_allow_once(origin, &t),
                Err(ApprovalError::InjectedOrAutomatedInputRejected)
            );
            assert_eq!(c.outcome, ConfirmationOutcome::Pending);
        }
        assert!(
            c.try_allow_once(ConfirmationInputOrigin::PhysicalKeyboard, &t)
                .is_ok()
        );
    }

    #[test]
    fn esc_and_timeout_both_deny() {
        let mut c1 = pending();
        c1.deny_via_escape();
        assert_eq!(c1.outcome, ConfirmationOutcome::Denied);

        let mut c2 = pending();
        c2.remaining_seconds = 1;
        assert_eq!(c2.tick_second(), ConfirmationOutcome::TimedOut);
        assert_eq!(
            c2.try_allow_once(
                ConfirmationInputOrigin::PhysicalMouse,
                &target(10, "Compose")
            ),
            Err(ApprovalError::TimedOut)
        );
    }

    #[test]
    fn target_change_invalidates_approval_and_forces_reconfirm() {
        let mut c = pending();
        let orig = target(10, "Compose");
        let changed = target(99, "Other Window");
        assert_eq!(
            c.try_allow_once(ConfirmationInputOrigin::PhysicalMouse, &changed),
            Err(ApprovalError::TargetChanged)
        );

        let mut c2 = pending();
        c2.try_allow_once(ConfirmationInputOrigin::PhysicalKeyboard, &orig)
            .unwrap();
        assert_eq!(
            c2.consume_approval(&changed),
            Err(ApprovalError::TargetChanged)
        );
    }

    #[test]
    fn approval_binds_process_element_and_payload() {
        let base = TargetFingerprint {
            app: "Outlook.exe".into(),
            window_title: "Compose".into(),
            window_id: 42,
            process_id: Some(1234),
            element_id: Some("btn_send".into()),
            payload_hash: Some(hash_payload("hello")),
        };
        let mut wrong_pid = base.clone();
        wrong_pid.process_id = Some(9999);
        let mut wrong_el = base.clone();
        wrong_el.element_id = Some("btn_delete".into());
        let mut wrong_payload = base.clone();
        wrong_payload.payload_hash = Some(hash_payload("goodbye"));

        for altered in [wrong_pid, wrong_el, wrong_payload] {
            let mut ctrl = ConfirmationController::new(
                "Send email",
                base.clone(),
                RiskCategory::Sending,
                ActionSource::Model,
                false,
                false,
            );
            assert_eq!(
                ctrl.try_allow_once(ConfirmationInputOrigin::PhysicalMouse, &altered),
                Err(ApprovalError::TargetChanged)
            );
        }
    }

    #[test]
    fn approval_is_single_use_and_password_is_strictly_refused() {
        let mut c = pending();
        let t = target(10, "Compose");
        c.try_allow_once(ConfirmationInputOrigin::PhysicalKeyboard, &t)
            .unwrap();
        assert!(c.consume_approval(&t).is_ok());
        assert_eq!(c.consume_approval(&t), Err(ApprovalError::AlreadyResolved));

        let mut pw = ConfirmationController::new(
            "Type into password field",
            t.clone(),
            RiskCategory::Credentials,
            ActionSource::Model,
            true,
            true,
        );
        assert!(pw.has_sensitive_text);
        assert_eq!(
            pw.try_allow_once(ConfirmationInputOrigin::PhysicalKeyboard, &t),
            Err(ApprovalError::PasswordRefusedInAskMode)
        );
    }

    #[test]
    fn render_confirm_prompt_screenshots() {
        use crate::ui::ConfirmPromptWindow;
        use slint::{
            ComponentHandle,
            platform::{
                Platform, PlatformError, WindowAdapter,
                software_renderer::{
                    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
                },
            },
        };
        use std::{cell::RefCell, path::PathBuf, rc::Rc};

        thread_local! {
            static W: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
        }
        struct P(Rc<MinimalSoftwareWindow>);
        impl Platform for P {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
                Ok(self.0.clone())
            }
        }
        let w = W.with(|s| {
            if let Some(w) = s.borrow().as_ref() {
                return w.clone();
            }
            let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
            let _ = slint::platform::set_platform(Box::new(P(w.clone())));
            *s.borrow_mut() = Some(w.clone());
            w
        });

        let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("screenshots")
            .join("confirm");
        std::fs::create_dir_all(&out_dir).unwrap();

        for (name, dark, pw_refused) in [
            ("confirm_light", false, false),
            ("confirm_dark", true, false),
            ("confirm_password_refused_light", false, true),
        ] {
            let lw = 520u32;
            let lh = if pw_refused { 310u32 } else { 336u32 };
            w.set_size(slint::PhysicalSize::new(lw, lh));
            w.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: 1.0,
            });
            let ui = ConfirmPromptWindow::new().unwrap();
            ui.set_dark_mode(dark);
            ui.set_password_refused(pw_refused);
            ui.set_has_sensitive_text(pw_refused);
            ui.set_action_summary(
                if pw_refused {
                    "Type into password field"
                } else {
                    "Click Send button in Outlook"
                }
                .into(),
            );
            ui.set_category_label(if pw_refused { "Credentials" } else { "Sending" }.into());
            ui.show().unwrap();

            let mut pixels = vec![
                PremultipliedRgbaColor {
                    red: if dark { 0x14 } else { 0xe9 },
                    green: if dark { 0x14 } else { 0xec },
                    blue: if dark { 0x14 } else { 0xf0 },
                    alpha: 0xff,
                };
                (lw * lh) as usize
            ];
            w.request_redraw();
            w.draw_if_needed(|r| {
                r.render(&mut pixels, lw as usize);
            });
            let mut rgba = Vec::with_capacity((lw * lh * 4) as usize);
            for p in pixels {
                rgba.extend_from_slice(&[p.red, p.green, p.blue, 255]);
            }
            let path = out_dir.join(format!("{name}.png"));
            image::save_buffer(&path, &rgba, lw, lh, image::ColorType::Rgba8).unwrap();
            assert!(path.exists());
        }
    }
}
