//! Aries Phase 5 Slint UI layer (command bar, theme, view models, and safety guards).
//!
//! Safety invariants enforced here:
//! - No network, disk, Credential Manager, or UIA work runs on the UI thread.
//! - Command bar accepts submissions only from real human keyboard input.
//! - Aries cannot synthesize its own command bar or stop hotkeys.
//! - Switching to Full mode is never exposed in the command bar or tray.

use crate::control::SessionState;

slint::include_modules!();

pub mod action_timer;
pub mod app;
pub mod app_notes;
pub mod bubble_win32;
pub mod bubbles;
pub mod confirm;
pub mod cursor_win32;
pub mod executor;
pub mod heard_line;
pub mod heartbeat;
pub mod ink;
pub mod keys_vm;
pub mod launch_at_login;
pub mod main_vm;
pub mod mark;
pub mod memory_vm;
pub mod model_picker;
pub mod quota_vm;
pub mod render;
pub mod reply_card;
pub mod schedule;
pub mod sessions;
pub mod setup;
pub mod state;
pub mod status_bar;
pub mod stt_models;
pub mod surface_win32;
pub mod update_ui;

/// Visual form of the floating Aries surface (`Orb -> Pill -> Panel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceForm {
    Orb,
    Pill,
    Panel,
}

/// Visual state of the floating Aries surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceState {
    Idle,
    Typing,
    Planning,
    Acting,
    WaitingConfirmation,
    WaitingForUser,
    Paused,
    Done,
    Failed,
    Stopped,
}

/// Recent request row shown inside the expanded Panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentRequestItem {
    pub title: slint::SharedString,
    pub meta: slint::SharedString,
    pub zero_calls: bool,
}

/// Default configurable global hotkeys (all simple two-key combinations).
pub const DEFAULT_COMMAND_BAR_HOTKEY: &str = "Alt+A";
pub const DEFAULT_STOP_HOTKEY: &str = "Alt+S";
pub const DEFAULT_MIC_HOTKEY: &str = "Alt+Space";

/// Who attempted to fill or submit the command bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionOrigin {
    HumanKeyboard,
    ModelOutput,
    Mcp,
    ScreenText,
    Memory,
}

/// Only real human keyboard input may submit a command through the command bar.
pub fn command_bar_accepts_submission(origin: SubmissionOrigin) -> bool {
    matches!(origin, SubmissionOrigin::HumanKeyboard)
}

/// Returns true if `chord` matches Aries's own command bar hotkey or stop hotkey.
/// Used to prevent model, memory, instant command, or MCP actions from synthesizing them.
pub fn is_own_hotkey_chord(chord: &str, command_bar_hotkey: &str, stop_hotkey: &str) -> bool {
    let norm = normalize_chord(chord);
    if norm.is_empty() {
        return false;
    }
    norm == normalize_chord(command_bar_hotkey)
        || norm == normalize_chord(stop_hotkey)
        || norm == "a+alt"
        || norm == "alt+s"
        || norm == "alt+space"
        || norm == "alt+ctrl+s"
        || norm == "alt+ctrl+space"
}

fn normalize_chord(chord: &str) -> String {
    let mut parts: Vec<String> = chord
        .split('+')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .map(|s| match s.as_str() {
            "control" | "ctrl" | "lctrl" | "rctrl" => "ctrl".to_string(),
            "option" | "alt" | "lalt" | "ralt" => "alt".to_string(),
            "spacebar" | "space" => "space".to_string(),
            other => other.to_string(),
        })
        .collect();
    parts.sort();
    parts.join("+")
}

/// Plain-language message when registering the command bar hotkey fails.
pub fn explain_hotkey_conflict(hotkey: &str) -> String {
    format!(
        "Could not register {hotkey} because another app is already using it. Open Settings to pick a different shortcut."
    )
}

/// Pure-Rust view model for the Slint command bar.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandBarViewModel {
    pub prompt_text: String,
    pub phase: BarPhase,
    pub status_detail: String,
    pub active_model: String,
    pub model_is_local: bool,
    pub full_mode_active: bool,
    pub stop_hotkey: String,
    pub dark_mode: bool,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    pub mic_state: state::MicState,
    pub voice_level: f32,
    pub wave_bands: [f32; 16],
    pub heard_sure: String,
    pub heard_unsure: String,
}

impl Default for CommandBarViewModel {
    fn default() -> Self {
        Self {
            prompt_text: String::new(),
            phase: BarPhase::Idle,
            status_detail: "Type a task and press Enter. Press Esc to close.".into(),
            active_model: "Gemini 2.5 Flash".into(),
            model_is_local: false,
            full_mode_active: false,
            stop_hotkey: DEFAULT_STOP_HOTKEY.into(),
            dark_mode: false,
            high_contrast: false,
            reduce_motion: false,
            mic_state: state::MicState::Off,
            voice_level: 0.0,
            wave_bands: [0.0; 16],
            heard_sure: String::new(),
            heard_unsure: String::new(),
        }
    }
}

impl CommandBarViewModel {
    /// Map the core `SessionState` into a command bar phase.
    pub fn phase_from_session(state: SessionState) -> BarPhase {
        match state {
            SessionState::Ready | SessionState::Listening | SessionState::Editing => BarPhase::Idle,
            SessionState::Running => BarPhase::Acting,
            SessionState::Reviewing => BarPhase::WaitingConfirmation,
            SessionState::Paused => BarPhase::Paused,
            SessionState::Terminated => BarPhase::Stopped,
        }
    }

    /// Push this view model onto a live Slint `CommandBarWindow`.
    pub fn apply_to(&self, window: &CommandBarWindow) {
        window.set_dark_mode(self.dark_mode);
        window.set_high_contrast(self.high_contrast);
        window.set_reduce_motion(self.reduce_motion);
        window.set_prompt_text(self.prompt_text.as_str().into());
        window.set_phase(self.phase);
        window.set_status_detail(self.status_detail.as_str().into());
        window.set_active_model(self.active_model.as_str().into());
        window.set_model_is_local(self.model_is_local);
        window.set_full_mode_active(self.full_mode_active);
        window.set_stop_hotkey(self.stop_hotkey.as_str().into());
        window.set_mic_state(match self.mic_state {
            state::MicState::Off => MicState::Off,
            state::MicState::Listening => MicState::Listening,
            state::MicState::Transcribing => MicState::Transcribing,
            state::MicState::Thinking => MicState::Thinking,
            state::MicState::Asking => MicState::Asking,
            state::MicState::Speaking => MicState::Speaking,
            state::MicState::Done => MicState::Done,
            state::MicState::Error => MicState::Error,
        });
        window.set_voice_level(self.voice_level.clamp(0.0, 1.0));
        window.set_wave_bands(slint::ModelRc::new(slint::VecModel::from(
            self.wave_bands.to_vec(),
        )));
        window.set_heard_sure(self.heard_sure.as_str().into());
        window.set_heard_unsure(self.heard_unsure.as_str().into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_bar_only_accepts_human_keyboard_submissions() {
        assert!(command_bar_accepts_submission(
            SubmissionOrigin::HumanKeyboard
        ));
        assert!(!command_bar_accepts_submission(
            SubmissionOrigin::ModelOutput
        ));
        assert!(!command_bar_accepts_submission(SubmissionOrigin::Mcp));
        assert!(!command_bar_accepts_submission(
            SubmissionOrigin::ScreenText
        ));
        assert!(!command_bar_accepts_submission(SubmissionOrigin::Memory));
    }

    #[test]
    fn own_hotkey_detection_blocks_variants_and_reordering() {
        assert!(is_own_hotkey_chord(
            "Alt+A",
            DEFAULT_COMMAND_BAR_HOTKEY,
            DEFAULT_STOP_HOTKEY
        ));
        assert!(is_own_hotkey_chord(
            "space+alt",
            DEFAULT_COMMAND_BAR_HOTKEY,
            DEFAULT_STOP_HOTKEY
        ));
        assert!(is_own_hotkey_chord(
            "s+alt",
            DEFAULT_COMMAND_BAR_HOTKEY,
            DEFAULT_STOP_HOTKEY
        ));
        assert!(is_own_hotkey_chord(
            "Alt+Ctrl+Space",
            DEFAULT_COMMAND_BAR_HOTKEY,
            DEFAULT_STOP_HOTKEY
        ));
        assert!(is_own_hotkey_chord(
            "control+alt+s",
            DEFAULT_COMMAND_BAR_HOTKEY,
            DEFAULT_STOP_HOTKEY
        ));
        assert!(is_own_hotkey_chord(
            "Ctrl+Shift+K",
            "Ctrl+Shift+K",
            DEFAULT_STOP_HOTKEY
        ));
        assert!(!is_own_hotkey_chord(
            "Ctrl+C",
            DEFAULT_COMMAND_BAR_HOTKEY,
            DEFAULT_STOP_HOTKEY
        ));
    }

    #[test]
    fn hotkey_conflict_message_is_plain_english() {
        let msg = explain_hotkey_conflict("Alt+A");
        assert!(msg.contains("Alt+A"));
        assert!(msg.contains("Settings"));
    }

    #[test]
    fn session_state_maps_to_expected_bar_phase() {
        assert_eq!(
            CommandBarViewModel::phase_from_session(SessionState::Ready),
            BarPhase::Idle
        );
        assert_eq!(
            CommandBarViewModel::phase_from_session(SessionState::Running),
            BarPhase::Acting
        );
        assert_eq!(
            CommandBarViewModel::phase_from_session(SessionState::Reviewing),
            BarPhase::WaitingConfirmation
        );
        assert_eq!(
            CommandBarViewModel::phase_from_session(SessionState::Paused),
            BarPhase::Paused
        );
        assert_eq!(
            CommandBarViewModel::phase_from_session(SessionState::Terminated),
            BarPhase::Stopped
        );
    }
}
