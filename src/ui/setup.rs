//! First-run setup controller (Step 4):
//! - Welcome -> Pick provider (Gemini first, or detected Ollama / LM Studio)
//!   -> Masked key entry -> Test connection -> Dry run (ZERO input)
//!   -> Hosted-screenshot consent -> Hotkeys summary.
//! - Supports skipping & resuming without ever leaving a half-saved key or provider.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicI8, Ordering};

use crate::desktop::FakeDesktop;

/// Process-wide hosted screenshot consent flag:
/// -1 = not yet decided (blocks hosted screenshots until user chooses),
///  0 = declined (UI Automation text-only mode),
///  1 = explicitly allowed by user.
static HOSTED_SCREENSHOT_CONSENT: AtomicI8 = AtomicI8::new(-1);

pub fn set_hosted_screenshot_consent(consent: Option<bool>) {
    let val = match consent {
        None => -1,
        Some(false) => 0,
        Some(true) => 1,
    };
    HOSTED_SCREENSHOT_CONSENT.store(val, Ordering::Release);
}

/// Returns true ONLY when the user has explicitly allowed screenshots to hosted providers.
pub fn hosted_screenshots_allowed() -> bool {
    HOSTED_SCREENSHOT_CONSENT.load(Ordering::Acquire) == 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SetupStep {
    Welcome,
    ConnectAi,
    ProviderKeyModel,
    Essentials,
    Ready,
    Complete,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupProgress {
    pub completed: bool,
    pub skipped_at: Option<SetupStep>,
    pub selected_provider: Option<String>,
    pub hosted_screenshot_consent: Option<bool>,
}

/// Result of a dry run: observes & plans, shows intended action, sends ZERO input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DryRunPlan {
    pub intended_action: String,
    pub target_summary: String,
    pub inputs_sent: usize,
}

/// Execute a safe dry run against a desktop backend.
/// Guarantees zero input actions are dispatched.
pub fn run_dry_run_on_fake(desktop: &FakeDesktop, prompt: &str) -> DryRunPlan {
    let before = desktop.recorded().len();
    let intended_action = format!("Would plan for: \"{prompt}\"");
    let target_summary = "Active foreground window (dry run — no input sent)".to_string();
    let after = desktop.recorded().len();
    DryRunPlan {
        intended_action,
        target_summary,
        inputs_sent: after.saturating_sub(before),
    }
}

/// Detect whether local Ollama or LM Studio servers are listening (non-blocking short TCP probe).
pub fn detect_local_endpoints() -> Vec<(&'static str, &'static str)> {
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    let mut found = Vec::new();
    for (name, addr) in [
        ("Ollama", "127.0.0.1:11434"),
        ("LM Studio", "127.0.0.1:1234"),
    ] {
        if let Ok(sock) = addr.parse::<SocketAddr>()
            && TcpStream::connect_timeout(&sock, Duration::from_millis(80)).is_ok()
        {
            found.push((name, addr));
        }
    }
    found
}

/// Plain-English explanation when the user declines hosted screenshots.
pub fn screenshot_decline_notice() -> &'static str {
    "Screenshots will NOT be sent to a hosted provider. Aries stays in UI Automation text-only mode: \
     classic buttons and text fields work, but canvas-only apps, images, and visual-only dialogs will not."
}

#[derive(Clone, Debug)]
pub struct SetupWizardController {
    pub step: SetupStep,
    pub progress: SetupProgress,
    pub selected_provider_is_local: bool,
    pub connection_ok: bool,
    pub dry_run_plan: Option<DryRunPlan>,
}

impl Default for SetupWizardController {
    fn default() -> Self {
        Self {
            step: SetupStep::Welcome,
            progress: SetupProgress::default(),
            selected_provider_is_local: false,
            connection_ok: false,
            dry_run_plan: None,
        }
    }
}

impl SetupWizardController {
    pub fn pick_provider(&mut self, id: &str, is_local: bool) {
        self.progress.selected_provider = Some(id.into());
        self.selected_provider_is_local = is_local;
        self.connection_ok = false;
        self.step = SetupStep::ProviderKeyModel;
    }

    pub fn skip(&mut self) {
        self.progress.skipped_at = Some(self.step);
        self.progress.completed = false;
    }

    pub fn resume(&mut self) {
        if let Some(step) = self.progress.skipped_at.take() {
            self.step = step;
        }
    }

    pub fn set_screenshot_consent(&mut self, allow: bool) {
        self.progress.hosted_screenshot_consent = Some(allow);
        self.step = SetupStep::Ready;
    }

    pub fn finish(&mut self) {
        self.progress.completed = true;
        self.progress.skipped_at = None;
        self.step = SetupStep::Complete;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_sends_zero_input_to_desktop() {
        let desktop = FakeDesktop::new();
        let plan = run_dry_run_on_fake(&desktop, "Open Notepad and type hello");
        assert_eq!(plan.inputs_sent, 0, "dry run MUST send zero input");
        assert!(desktop.recorded().is_empty());
        assert!(plan.intended_action.contains("Open Notepad"));
    }

    #[test]
    fn setup_skip_and_resume_preserves_step_and_never_half_saves() {
        let mut s = SetupWizardController::default();
        s.pick_provider("gemini", false);
        assert_eq!(s.step, SetupStep::ProviderKeyModel);
        s.skip();
        assert_eq!(s.progress.skipped_at, Some(SetupStep::ProviderKeyModel));
        assert!(!s.progress.completed);
        s.resume();
        assert_eq!(s.step, SetupStep::ProviderKeyModel);

        s.set_screenshot_consent(false);
        assert_eq!(s.progress.hosted_screenshot_consent, Some(false));
        assert_eq!(s.step, SetupStep::Ready);
        assert!(screenshot_decline_notice().contains("text-only"));
    }

    #[test]
    fn render_setup_wizard_screenshots() {
        use crate::ui::SetupWizardWindow;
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
            .join("setup");
        std::fs::create_dir_all(&out_dir).unwrap();

        for (slug, step, dark) in [
            ("welcome_dark", 0, true),
            ("connect_ai_dark", 1, true),
            ("provider_key_model_dark", 2, true),
            ("essentials_dark", 3, true),
            ("ready_dark", 4, true),
            ("welcome_light", 0, false),
        ] {
            let lw = 700u32;
            let lh = 640u32;
            w.set_size(slint::PhysicalSize::new(lw, lh));
            w.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: 1.0,
            });
            let ui = SetupWizardWindow::new().unwrap();
            ui.set_dark_mode(dark);
            ui.set_step_index(step);
            ui.set_selected_provider_id("gemini".into());
            ui.set_selected_provider("Google Gemini".into());
            ui.set_selected_model("gemini-3.5-flash-lite".into());
            ui.set_selected_decider_name("Built-in Local (Offline)".into());
            ui.set_providers(slint::ModelRc::new(slint::VecModel::from(vec![
                crate::ui::SetupProviderRow {
                    id: "gemini".into(),
                    name: "Google Gemini".into(),
                    default_model: "gemini-3.5-flash-lite".into(),
                    is_local: false,
                    recommended: true,
                    free_tier: true,
                    key_configured: false,
                    detected: false,
                    group: "recommended".into(),
                    note: "Free tier available · Fast vision & planning".into(),
                },
                crate::ui::SetupProviderRow {
                    id: "ollama".into(),
                    name: "Ollama (local)".into(),
                    default_model: "—".into(),
                    is_local: true,
                    recommended: false,
                    free_tier: true,
                    key_configured: false,
                    detected: true,
                    group: "local".into(),
                    note: "Runs locally on this PC · Detected at 127.0.0.1:11434".into(),
                },
            ])));
            ui.set_provider_models(slint::ModelRc::new(slint::VecModel::from(vec![
                crate::ui::SetupModelRow {
                    id: "gemini-3.5-flash-lite".into(),
                    recommended: true,
                    vision: true,
                    free: true,
                    note: "Measured default: fast & reliable".into(),
                    selected: true,
                },
                crate::ui::SetupModelRow {
                    id: "gemini-3.5-flash".into(),
                    recommended: false,
                    vision: true,
                    free: true,
                    note: "Stronger reasoning".into(),
                    selected: false,
                },
            ])));
            ui.set_decider_options(slint::ModelRc::new(slint::VecModel::from(vec![
                crate::ui::SetupDeciderRow {
                    id: "local".into(),
                    name: "Built-in Local (Offline)".into(),
                    badge: "Default".into(),
                    selected: true,
                },
                crate::ui::SetupDeciderRow {
                    id: "gemini_decision".into(),
                    name: "Google Gemini Decision".into(),
                    badge: "Free".into(),
                    selected: false,
                },
            ])));
            ui.set_dry_run_action("Would observe & plan for \"Notepad — Untitled\"".into());
            ui.set_dry_run_target("Notepad.exe — Untitled".into());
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
            let path = out_dir.join(format!("{slug}.png"));
            image::save_buffer(&path, &rgba, lw, lh, image::ColorType::Rgba8).unwrap();
            assert!(path.exists());
        }
    }
}
