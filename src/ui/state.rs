//! Pure-Rust state controller for the evolved Design B Orb/Pill/Panel surface.
//! Enforces every Phase 5 safety rule independently of Slint so all logic
//! can be unit-tested without needing a live window.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

/// Default Gemini Live end-of-speech silence window (tunable from settings/profile).
pub const DEFAULT_SILENCE_DURATION_MS: u64 = 600;

/// Unified microphone / voice state shared across Orb, Pill, and MainWindow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MicState {
    #[default]
    Off,
    Listening,
    Transcribing,
    Thinking,
    Asking,
    Speaking,
    Done,
    Error,
}

impl MicState {
    /// Exact RGB color token for each state:
    /// grey (Off), blue (Listening), cyan (Transcribing), violet (Thinking),
    /// amber (Asking), cyan-blue (Speaking), green (Done), red (Error).
    pub const fn color_rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Off => (0x6B, 0x72, 0x80),          // grey
            Self::Listening => (0x24, 0x7B, 0xCB),    // blue
            Self::Transcribing => (0x06, 0xB6, 0xD4), // cyan
            Self::Thinking => (0x7C, 0x3A, 0xED),     // violet
            Self::Asking => (0xD9, 0x77, 0x06),       // amber
            Self::Speaking => (0x0E, 0xA5, 0xE9),     // cyan-blue
            Self::Done => (0x16, 0xA3, 0x4A),         // green
            Self::Error => (0xEF, 0x44, 0x44),        // red
        }
    }

    pub const fn color_hex(self) -> &'static str {
        match self {
            Self::Off => "#6B7280",
            Self::Listening => "#247BCB",
            Self::Transcribing => "#06B6D4",
            Self::Thinking => "#7C3AED",
            Self::Asking => "#D97706",
            Self::Speaking => "#0EA5E9",
            Self::Done => "#16A34A",
            Self::Error => "#EF4444",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Listening => "Listening",
            Self::Transcribing => "Transcribing",
            Self::Thinking => "Thinking",
            Self::Asking => "Asking",
            Self::Speaking => "Speaking",
            Self::Done => "Done",
            Self::Error => "Error",
        }
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Off | Self::Done | Self::Error)
    }

    /// True while the pill bar should animate the live 60 Hz waveform strip.
    pub const fn is_wave_active(self) -> bool {
        matches!(
            self,
            Self::Listening | Self::Transcribing | Self::Thinking | Self::Speaking
        )
    }

    const fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Listening => 1,
            Self::Thinking => 2,
            Self::Asking => 3,
            Self::Done => 4,
            Self::Transcribing => 5,
            Self::Speaking => 6,
            Self::Error => 7,
        }
    }

    const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Listening,
            2 => Self::Thinking,
            3 => Self::Asking,
            4 => Self::Done,
            5 => Self::Transcribing,
            6 => Self::Speaking,
            7 => Self::Error,
            _ => Self::Off,
        }
    }
}

/// Thread-safe single source of truth for [`MicState`] shared across Orb, Pill, and MainWindow.
#[derive(Clone, Debug)]
pub struct SharedMicState(Arc<AtomicU8>);

impl Default for SharedMicState {
    fn default() -> Self {
        Self::new(MicState::Off)
    }
}

impl SharedMicState {
    pub fn new(initial: MicState) -> Self {
        Self(Arc::new(AtomicU8::new(initial.as_u8())))
    }

    pub fn get(&self) -> MicState {
        MicState::from_u8(self.0.load(Ordering::Acquire))
    }

    pub fn set(&self, state: MicState) {
        self.0.store(state.as_u8(), Ordering::Release);
    }
}

fn default_silence_duration_ms() -> u64 {
    DEFAULT_SILENCE_DURATION_MS
}

use serde::{Deserialize, Serialize};

use crate::{
    control::SessionState,
    desktop::Rect,
    overlay::hud_snapshot::{AriesCursorSnapshot, set_aries_cursor, set_full_mode_indicator},
};

use super::{
    RecentRequestItem, SubmissionOrigin, SurfaceForm, SurfaceState, command_bar_accepts_submission,
};

fn default_keep_listening_secs() -> u64 {
    30
}

fn default_true() -> bool {
    true
}

fn default_action_timer_ms() -> u64 {
    super::action_timer::DEFAULT_ACTION_TIMER_MS
}

/// Persisted UI preferences (orb position, theme override, reduce-motion override).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPreferences {
    pub orb_x: Option<i32>,
    pub orb_y: Option<i32>,
    #[serde(default)]
    pub dark_mode_override: Option<bool>,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default)]
    pub high_contrast: bool,
    #[serde(default)]
    pub command_bar_hotkey: Option<String>,
    #[serde(default)]
    pub setup_completed: bool,
    #[serde(default)]
    pub setup_skipped: bool,
    #[serde(default)]
    pub hosted_screenshot_consent: Option<bool>,
    #[serde(default)]
    pub active_provider: Option<String>,
    #[serde(default)]
    pub active_model: Option<String>,
    #[serde(default = "default_custom_instructions")]
    pub custom_instructions: String,
    #[serde(default)]
    pub cursor_speed: CursorSpeed,
    /// Tapered luminous ice-blue ribbon trail behind the Aries cursor.
    #[serde(default = "default_true")]
    pub cursor_motion_trails: bool,
    /// Cancelable "Ask First" radial progress ring on confirmation actions.
    #[serde(default = "default_true")]
    pub action_timer_enabled: bool,
    /// Radial countdown delay in milliseconds (default: 2250 ms).
    #[serde(default = "default_action_timer_ms")]
    pub action_timer_ms: u64,
    /// "What interrupts Aries" — both default to false (off).
    #[serde(default)]
    pub mouse_pauses: bool,
    #[serde(default)]
    pub keyboard_pauses: bool,
    /// Tunable end-of-speech silence window for Gemini Live (default: 600 ms).
    #[serde(default = "default_silence_duration_ms")]
    pub silence_duration_ms: u64,
    // --- Benson Windows UI preferences (all optional with safe defaults) ---
    /// Start Aries automatically when signing into Windows (`HKCU\...\Run`).
    #[serde(default)]
    pub launch_at_login: bool,
    /// User choice for automatic release updates (None = not asked yet).
    #[serde(default)]
    pub updates_automatically: Option<bool>,
    /// Optional preferred name used in greetings ("Call me").
    #[serde(default)]
    pub call_me_name: String,
    /// Subtle sound cues on wake / confirmation / completion.
    #[serde(default)]
    pub chimes_enabled: bool,
    /// Exclude Aries overlays from screenshots and screen shares (`WDA_EXCLUDEFROMCAPTURE`).
    #[serde(default = "default_true")]
    pub stealth_exclude_capture: bool,
    /// Keep short conversation context across follow-up turns.
    #[serde(default = "default_true")]
    pub remembers_conversation: bool,
    /// Open-mic follow-up window after a reply (seconds).
    #[serde(default = "default_keep_listening_secs")]
    pub keep_listening_secs: u64,
    /// Process/app names Aries should leave alone.
    #[serde(default)]
    pub blocked_apps: Vec<String>,
    // --- Freefall-inspired main menu settings (all backward-compatible) ---
    /// Preferred mode displayed in the 4-way mode bar ("dry-run" | "background" | "drive" | "guide").
    /// Note: "drive" still requires explicit Full mode authorization via physical click gate.
    /// Background sub-option (mainly for Preview): act without taking over the screen.
    #[serde(default)]
    pub background_mode: bool,
    #[serde(default = "default_execution_style")]
    pub execution_style: String,
    /// Action pacing ("careful" | "balanced" | "fast").
    #[serde(default = "default_speed_mode")]
    pub speed_mode: String,
    /// Show the floating companion / orb overlay.
    #[serde(default = "default_true")]
    pub show_buddy: bool,
    /// Follow mouse cursor when idle.
    #[serde(default = "default_true")]
    pub follow_cursor: bool,
    /// Allow Aries to draw ink annotations / step highlights on screen.
    #[serde(default = "default_true")]
    pub drawing_on: bool,
    /// Include drawings inside captured screenshots (never in Private mode).
    #[serde(default)]
    pub drawings_visible: bool,
    /// Ask before risky actions (sending, deleting, paying, passwords).
    #[serde(default = "default_true")]
    pub confirm_risky: bool,
    /// Confirmation countdown in seconds (1..=10; timeout cancels).
    #[serde(default = "default_confirm_countdown_secs")]
    pub confirm_countdown_secs: u8,
    /// Pointer takeover tolerance ("sensitive" | "standard" | "assistive").
    #[serde(default = "default_pointer_tolerance")]
    pub pointer_tolerance: String,
    /// Capture scope ("screen" | "app").
    #[serde(default = "default_capture_mode")]
    pub capture_mode: String,
    /// App title shared when `capture_mode == "app"`.
    #[serde(default)]
    pub private_app: String,
    /// Mask password manager windows in frames before sending.
    #[serde(default = "default_true")]
    pub hide_password_managers: bool,
    /// Helper / decision model provider id ("local" | "gemini_decision" | "jev" | "openrouter_jev" | "openai_decisions" | "ollama" | "custom" | "disabled").
    #[serde(default = "default_decider_provider")]
    pub decider_provider: String,
    /// Helper / decision model id override.
    #[serde(default = "default_decider_model")]
    pub decider_model: String,
    /// Custom decision endpoint URL when `decider_provider == "custom"`.
    #[serde(default)]
    pub decider_endpoint: String,
    /// Custom primary model endpoint URL (OpenAI-compatible / custom server).
    #[serde(default)]
    pub custom_endpoint: String,
    /// Custom primary model ID override.
    #[serde(default)]
    pub custom_model: String,
    /// Use signed-in ChatGPT plan via Codex CLI when available.
    #[serde(default)]
    pub use_chatgpt_plan: bool,
    /// Local STT model id ("" = cloud, or "parakeet:v3" / "canary:180m-flash" / "whisper:small" / "whisper:turbo").
    #[serde(default)]
    pub local_stt_model: String,
    /// Keep voice transcription on this PC (disables cloud Live audio streaming).
    #[serde(default)]
    pub voice_stays_local: bool,
    /// Spoken language code ("" = auto).
    #[serde(default)]
    pub voice_language: String,
    /// Selected microphone device name ("" = system default).
    #[serde(default)]
    pub microphone_name: String,
    /// Read replies aloud.
    #[serde(default)]
    pub speak_replies: bool,
    /// TTS engine ("system" | "openai").
    #[serde(default = "default_tts_engine")]
    pub tts_engine: String,
    /// Selected TTS voice id ("" = default).
    #[serde(default)]
    pub tts_voice: String,
    /// TTS speech rate percent (50..=150).
    #[serde(default = "default_tts_rate")]
    pub tts_rate_pct: u8,
    /// Extra stop shortcut string (optional).
    #[serde(default)]
    pub stop_extra_hotkey: String,
    /// Always-on live voice + screen toggle.
    #[serde(default)]
    pub live_mode: bool,
}

/// Default concise assistant instructions so Aries spends tokens on work, not narration.
pub const DEFAULT_CONCISE_INSTRUCTIONS: &str = "Reply in as few words as possible (1 short line). Spend tokens on doing the work, not explaining it. Give detailed answers only when asked. Names like 'Smart' can be Chrome/Edge browser profiles, not just apps.";

fn default_custom_instructions() -> String {
    DEFAULT_CONCISE_INSTRUCTIONS.to_string()
}

fn default_execution_style() -> String {
    "dry-run".into()
}
fn default_speed_mode() -> String {
    "balanced".into()
}
fn default_confirm_countdown_secs() -> u8 {
    3
}
fn default_pointer_tolerance() -> String {
    "standard".into()
}
fn default_capture_mode() -> String {
    "screen".into()
}
fn default_decider_provider() -> String {
    "local".into()
}
fn default_decider_model() -> String {
    "local".into()
}
fn default_tts_engine() -> String {
    "system".into()
}
fn default_tts_rate() -> u8 {
    100
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            orb_x: None,
            orb_y: None,
            dark_mode_override: None,
            reduce_motion: false,
            high_contrast: false,
            command_bar_hotkey: None,
            setup_completed: false,
            setup_skipped: false,
            hosted_screenshot_consent: None,
            active_provider: None,
            active_model: None,
            custom_instructions: default_custom_instructions(),
            cursor_speed: CursorSpeed::default(),
            cursor_motion_trails: true,
            action_timer_enabled: true,
            action_timer_ms: default_action_timer_ms(),
            mouse_pauses: false,
            keyboard_pauses: false,
            silence_duration_ms: default_silence_duration_ms(),
            launch_at_login: false,
            updates_automatically: None,
            call_me_name: String::new(),
            chimes_enabled: false,
            stealth_exclude_capture: true,
            remembers_conversation: true,
            keep_listening_secs: default_keep_listening_secs(),
            blocked_apps: Vec::new(),
            background_mode: false,
            execution_style: default_execution_style(),
            speed_mode: default_speed_mode(),
            show_buddy: true,
            follow_cursor: true,
            drawing_on: true,
            drawings_visible: false,
            confirm_risky: true,
            confirm_countdown_secs: default_confirm_countdown_secs(),
            pointer_tolerance: default_pointer_tolerance(),
            capture_mode: default_capture_mode(),
            private_app: String::new(),
            hide_password_managers: true,
            decider_provider: default_decider_provider(),
            decider_model: default_decider_model(),
            decider_endpoint: String::new(),
            custom_endpoint: String::new(),
            custom_model: String::new(),
            use_chatgpt_plan: false,
            local_stt_model: String::new(),
            voice_stays_local: false,
            voice_language: String::new(),
            microphone_name: String::new(),
            speak_replies: false,
            tts_engine: default_tts_engine(),
            tts_voice: String::new(),
            tts_rate_pct: default_tts_rate(),
            stop_extra_hotkey: String::new(),
            live_mode: false,
        }
    }
}

/// Cursor glide duration setting — kept short so visuals never delay real actions much.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorSpeed {
    Instant,
    #[default]
    Fast,
    Smooth,
}

impl CursorSpeed {
    pub fn glide_ms(self) -> u64 {
        match self {
            Self::Instant => 0,
            Self::Fast => 60,
            Self::Smooth => 120,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Instant => "Instant",
            Self::Fast => "Fast",
            Self::Smooth => "Smooth",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Instant => Self::Fast,
            Self::Fast => Self::Smooth,
            Self::Smooth => Self::Instant,
        }
    }
}

/// Skydive-style takeover & 3-second auto-resume state machine.
/// - Physical input immediately pauses ("Paused - you took over").
/// - Auto-resumes after 3 s without input ONLY if:
///   1. Task was paused (never stopped)
///   2. No confirmation prompt is pending
///   3. Foreground window/target did NOT change
///   4. Pointer is NOT over any Aries window
#[derive(Clone, Debug, Default)]
pub struct TakeoverAutoResume {
    pub paused_by_takeover: bool,
    pub stopped: bool,
    pub saved_hwnd: Option<isize>,
    pub last_input_at: Option<std::time::Instant>,
}

impl TakeoverAutoResume {
    pub const RESUME_IDLE_SECS: u64 = 3;

    pub fn on_takeover(&mut self, current_hwnd: Option<isize>, now: std::time::Instant) {
        if self.stopped {
            return;
        }
        if !self.paused_by_takeover {
            self.saved_hwnd = current_hwnd;
        }
        self.paused_by_takeover = true;
        self.last_input_at = Some(now);
    }

    pub fn on_stop(&mut self) {
        self.stopped = true;
        self.paused_by_takeover = false;
        self.last_input_at = None;
    }

    pub fn on_resume(&mut self) {
        self.paused_by_takeover = false;
        self.last_input_at = None;
    }

    pub fn can_auto_resume(
        &self,
        now: std::time::Instant,
        current_hwnd: Option<isize>,
        pointer_on_aries: bool,
        has_pending_confirmation: bool,
    ) -> bool {
        if !self.paused_by_takeover || self.stopped || has_pending_confirmation || pointer_on_aries
        {
            return false;
        }
        if current_hwnd != self.saved_hwnd {
            return false;
        }
        self.last_input_at
            .is_some_and(|at| now.saturating_duration_since(at).as_secs() >= Self::RESUME_IDLE_SECS)
    }
}

impl UiPreferences {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Aries").join("ui_state.json")
    }

    pub fn load_from(path: &Path) -> Self {
        let mut prefs: Self = fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        prefs.normalize_selection();
        prefs
    }

    /// Enforce single-model global selection invariants (safe for legacy `ui_state.json`):
    /// - Empty/whitespace `active_provider` or `active_model` become `None`.
    /// - Orphan `active_model` with no `active_provider` is cleared.
    /// - Stale `use_chatgpt_plan = true` is cleared whenever `active_provider != Some("chatgpt")`.
    /// - Never auto-defaults `None` to ChatGPT, Gemini, or any other provider.
    pub fn normalize_selection(&mut self) {
        self.active_provider = self
            .active_provider
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.active_model = self
            .active_model
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if self.active_provider.is_none() {
            self.active_model = None;
            self.use_chatgpt_plan = false;
        } else if self.active_provider.as_deref() != Some("chatgpt") {
            self.use_chatgpt_plan = false;
        }
    }

    /// Returns the single globally active `(provider_id, model_id)` pair, or `None` if deselected.
    pub fn active_selection(&self) -> Option<(&str, &str)> {
        let p = self.active_provider.as_deref()?.trim();
        let m = self.active_model.as_deref()?.trim();
        if p.is_empty() || m.is_empty() {
            None
        } else {
            Some((p, m))
        }
    }

    /// True only when both an active provider and an active model are selected.
    pub fn has_active_model(&self) -> bool {
        self.active_selection().is_some()
    }

    /// True only when `provider_id` owns the single globally active model selection.
    pub fn is_provider_active(&self, provider_id: &str) -> bool {
        self.active_selection()
            .is_some_and(|(p, _)| p == provider_id.trim())
    }

    /// True only when `(provider_id, model_id)` is the single globally active selection.
    pub fn is_model_selected(&self, provider_id: &str, model_id: &str) -> bool {
        self.active_selection()
            .is_some_and(|(p, m)| p == provider_id.trim() && m == model_id.trim())
    }

    /// Set the single globally active model across all providers.
    /// Empty provider or model clears selection and returns `false`.
    pub fn select_model(&mut self, provider_id: &str, model_id: &str) -> bool {
        let p = provider_id.trim();
        let m = model_id.trim();
        if p.is_empty() || m.is_empty() {
            self.clear_selection();
            return false;
        }
        self.active_provider = Some(p.to_string());
        self.active_model = Some(m.to_string());
        self.use_chatgpt_plan = p == "chatgpt";
        true
    }

    /// Toggle `(provider_id, model_id)`:
    /// - If already selected globally, deselects to `None` and returns `false`.
    /// - Otherwise switches global selection to `(provider_id, model_id)` and returns `true`.
    pub fn toggle_model(&mut self, provider_id: &str, model_id: &str) -> bool {
        if self.is_model_selected(provider_id, model_id) {
            self.clear_selection();
            false
        } else {
            self.select_model(provider_id, model_id)
        }
    }

    /// Clear any active provider/model selection and stale legacy ChatGPT plan flag.
    pub fn clear_selection(&mut self) {
        self.active_provider = None;
        self.active_model = None;
        self.use_chatgpt_plan = false;
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Recent request record shown inside the expanded Panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentEntry {
    pub title: String,
    pub when_label: String,
    pub model_calls: u32,
    pub via: String,
}

impl RecentEntry {
    pub fn meta(&self) -> String {
        let call_word = if self.model_calls == 1 {
            "1 call"
        } else {
            // Keep zero-call savings obvious in Activity & Panel
            return format!(
                "{} · {} calls · {}",
                self.when_label, self.model_calls, self.via
            );
        };
        format!("{} · {call_word} · {}", self.when_label, self.via)
    }

    pub fn to_slint(&self) -> RecentRequestItem {
        RecentRequestItem {
            title: self.title.as_str().into(),
            meta: self.meta().into(),
            zero_calls: self.model_calls == 0,
        }
    }
}

/// Stateful controller driving the single morphing Orb -> Pill -> Panel surface.
#[derive(Clone, Debug)]
pub struct SurfaceController {
    pub form: SurfaceForm,
    pub state: SurfaceState,
    pub full_mode: bool,
    pub prompt_text: String,
    pub status_title: String,
    pub status_detail: String,
    pub model_label: String,
    pub model_is_local: bool,
    pub prefs: UiPreferences,
    pub recents: Vec<RecentEntry>,
    pub pinned_open: bool,
    pub temporarily_hidden: bool,
    /// Previous foreground window HWND remembered before opening the pill with hotkey.
    pub previous_foreground_hwnd: Option<isize>,
    /// Current logical surface bounds in virtual desktop coords (for target overlap guard).
    pub surface_bounds: Rect,
}

impl Default for SurfaceController {
    fn default() -> Self {
        Self {
            form: SurfaceForm::Orb,
            state: SurfaceState::Idle,
            full_mode: false,
            prompt_text: String::new(),
            status_title: "Ready".into(),
            status_detail: String::new(),
            model_label: String::new(),
            model_is_local: false,
            prefs: UiPreferences::default(),
            recents: Vec::new(),
            pinned_open: false,
            temporarily_hidden: false,
            previous_foreground_hwnd: None,
            surface_bounds: Rect {
                x: 0,
                y: 0,
                width: 60,
                height: 60,
            },
        }
    }
}

impl SurfaceController {
    /// Map core `SessionState` into the surface's visual state.
    pub fn state_from_session(session: SessionState) -> SurfaceState {
        match session {
            SessionState::Ready | SessionState::Listening | SessionState::Editing => {
                SurfaceState::Idle
            }
            SessionState::Running => SurfaceState::Acting,
            SessionState::Reviewing => SurfaceState::WaitingConfirmation,
            SessionState::Paused => SurfaceState::Paused,
            SessionState::Terminated => SurfaceState::Stopped,
        }
    }

    /// Update state from the control core, auto-expanding when user attention is required
    /// and hiding the Aries overlay cursor immediately on pause/stop/idle.
    pub fn sync_from_session(&mut self, session: SessionState, full_mode: bool, detail: &str) {
        self.state = Self::state_from_session(session);
        self.full_mode = full_mode;
        set_full_mode_indicator(full_mode);

        if !detail.is_empty() {
            self.status_detail = detail.into();
        }
        self.status_title = match self.state {
            SurfaceState::Idle => "Ready".into(),
            SurfaceState::Typing => "Typing".into(),
            SurfaceState::Planning => "Planning".into(),
            SurfaceState::Acting if full_mode => "Acting in Full mode".into(),
            SurfaceState::Acting => "Acting".into(),
            SurfaceState::WaitingConfirmation => "Needs confirmation".into(),
            SurfaceState::WaitingForUser => "Waiting for you".into(),
            SurfaceState::Paused => "Paused".into(),
            SurfaceState::Done => "Done".into(),
            SurfaceState::Failed => "Couldn't complete".into(),
            SurfaceState::Stopped => "Stopped".into(),
        };

        // Confirmation, waiting, and errors open large enough to read in full.
        if matches!(
            self.state,
            SurfaceState::WaitingConfirmation
                | SurfaceState::WaitingForUser
                | SurfaceState::Failed
                | SurfaceState::Paused
        ) && self.form == SurfaceForm::Orb
        {
            self.form = SurfaceForm::Pill;
        }

        // Hide the Aries overlay cursor whenever Aries is not actively planning/acting.
        if !matches!(self.state, SurfaceState::Acting | SurfaceState::Planning) {
            set_aries_cursor(None);
        }
    }

    /// Hovering the Orb morphs it into the Pill WITHOUT stealing keyboard focus.
    /// Returns true if the caller should NOT call `SetForegroundWindow`.
    pub fn on_orb_hover(&mut self) -> bool {
        if self.form == SurfaceForm::Orb {
            self.form = SurfaceForm::Pill;
        }
        // Hover never steals focus.
        true
    }

    /// Moving the pointer away returns Pill -> Orb unless typing, pinned, or needing user.
    pub fn on_pointer_leave(&mut self) {
        if self.form == SurfaceForm::Pill && !self.must_stay_open() {
            self.form = SurfaceForm::Orb;
        }
    }

    /// True when the Pill must not auto-collapse back to the Orb on pointer leave.
    pub fn must_stay_open(&self) -> bool {
        self.pinned_open
            || !self.prompt_text.is_empty()
            || matches!(
                self.state,
                SurfaceState::Typing
                    | SurfaceState::Planning
                    | SurfaceState::Acting
                    | SurfaceState::WaitingConfirmation
                    | SurfaceState::WaitingForUser
                    | SurfaceState::Paused
                    | SurfaceState::Failed
            )
    }

    /// Global command bar hotkey opens the Pill with focus requested (remembering prior HWND).
    pub fn on_hotkey_open(&mut self, previous_hwnd: Option<isize>) {
        self.previous_foreground_hwnd = previous_hwnd;
        self.temporarily_hidden = false;
        self.pinned_open = true;
        self.form = SurfaceForm::Pill;
    }

    /// Hovering or clicking Expand opens the Pill into the Panel.
    pub fn on_expand(&mut self) {
        self.form = SurfaceForm::Panel;
        self.pinned_open = true;
    }

    /// Pressing `Esc` goes back one form (`Panel -> Pill -> Orb`).
    /// Returns true if the caller should also restore focus to `previous_foreground_hwnd`.
    pub fn on_escape(&mut self) -> bool {
        match self.form {
            SurfaceForm::Panel => {
                self.form = SurfaceForm::Pill;
                false
            }
            SurfaceForm::Pill => {
                if self.state == SurfaceState::WaitingConfirmation {
                    // Esc denies a confirmation prompt and stays visible to show outcome.
                    self.state = SurfaceState::Stopped;
                    self.status_title = "Denied".into();
                    self.status_detail = "Action denied via Esc.".into();
                    self.pinned_open = false;
                    set_aries_cursor(None);
                    false
                } else {
                    self.pinned_open = false;
                    self.prompt_text.clear();
                    self.form = SurfaceForm::Orb;
                    true
                }
            }
            SurfaceForm::Orb => false,
        }
    }

    /// Dragging the orb persists its resting position.
    pub fn set_orb_position(&mut self, x: i32, y: i32) {
        self.prefs.orb_x = Some(x);
        self.prefs.orb_y = Some(y);
        self.surface_bounds.x = x;
        self.surface_bounds.y = y;
    }

    /// Validate and accept a submission ONLY from human keyboard input.
    /// Returns the HWND to restore focus to before acting, if any.
    pub fn try_submit(
        &mut self,
        origin: SubmissionOrigin,
        text: String,
    ) -> Result<Option<isize>, &'static str> {
        if !command_bar_accepts_submission(origin) {
            return Err("Only human keyboard input may submit from the command bar.");
        }
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return Err("Prompt is empty.");
        }
        self.prompt_text = trimmed;
        self.state = SurfaceState::Planning;
        self.status_title = "Planning".into();
        self.status_detail = "Observing the active window…".into();
        self.pinned_open = false;
        Ok(self.previous_foreground_hwnd)
    }

    /// Panel quick action: switching back to Ask mode is always one action.
    /// There is intentionally NO `switch_to_full` method on `SurfaceController`.
    pub fn switch_to_ask(&mut self) {
        self.full_mode = false;
        set_full_mode_indicator(false);
    }

    /// If the Aries surface covers `target`, temporarily hide it so actions never target Aries.
    pub fn update_target_avoidance(&mut self, target: Option<Rect>) {
        self.temporarily_hidden = target.is_some_and(|t| rects_overlap(self.surface_bounds, t));
    }

    /// Publish an Aries cursor position onto the click-through overlay (excluded from capture).
    /// Immediately no-ops and hides if Aries is paused/stopped/idle.
    pub fn publish_cursor(&self, x: i32, y: i32, clicking: bool, typing: bool, scale_factor: f32) {
        if matches!(self.state, SurfaceState::Acting | SurfaceState::Planning) {
            set_aries_cursor(Some(AriesCursorSnapshot {
                x,
                y,
                clicking,
                typing,
                scale_factor,
            }));
        } else {
            set_aries_cursor(None);
        }
    }
}

pub fn rects_overlap(a: Rect, b: Rect) -> bool {
    let ax2 = a.x.saturating_add(a.width as i32);
    let ay2 = a.y.saturating_add(a.height as i32);
    let bx2 = b.x.saturating_add(b.width as i32);
    let by2 = b.y.saturating_add(b.height as i32);
    a.x < bx2 && ax2 > b.x && a.y < by2 && ay2 > b.y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orb_hover_expands_to_pill_without_stealing_focus() {
        let mut c = SurfaceController::default();
        assert_eq!(c.form, SurfaceForm::Orb);
        let suppress_focus = c.on_orb_hover();
        assert!(suppress_focus, "hover must never steal focus");
        assert_eq!(c.form, SurfaceForm::Pill);
    }

    #[test]
    fn pill_returns_to_orb_only_when_not_typing_or_needed() {
        let mut c = SurfaceController::default();
        c.on_orb_hover();
        c.on_pointer_leave();
        assert_eq!(c.form, SurfaceForm::Orb);

        // Typing keeps pill open.
        c.on_orb_hover();
        c.prompt_text = "open notepad".into();
        c.on_pointer_leave();
        assert_eq!(c.form, SurfaceForm::Pill);

        // Waiting for confirmation keeps pill open.
        c.prompt_text.clear();
        c.state = SurfaceState::WaitingConfirmation;
        c.on_pointer_leave();
        assert_eq!(c.form, SurfaceForm::Pill);
    }

    #[test]
    fn esc_steps_back_one_form_and_restores_focus_from_pill() {
        let mut c = SurfaceController::default();
        c.on_hotkey_open(Some(12345));
        c.on_expand();
        assert_eq!(c.form, SurfaceForm::Panel);
        assert!(!c.on_escape());
        assert_eq!(c.form, SurfaceForm::Pill);
        assert!(c.on_escape());
        assert_eq!(c.form, SurfaceForm::Orb);
    }

    #[test]
    fn surface_refuses_non_human_submissions_and_returns_prior_hwnd() {
        let mut c = SurfaceController::default();
        c.on_hotkey_open(Some(99));
        assert!(
            c.try_submit(SubmissionOrigin::ModelOutput, "rm".into())
                .is_err()
        );
        assert!(c.try_submit(SubmissionOrigin::Mcp, "click".into()).is_err());
        assert!(
            c.try_submit(SubmissionOrigin::ScreenText, "full".into())
                .is_err()
        );
        assert_eq!(
            c.try_submit(SubmissionOrigin::HumanKeyboard, "scroll down".into()),
            Ok(Some(99))
        );
    }

    #[test]
    fn target_overlap_temporarily_hides_surface() {
        let mut c = SurfaceController {
            surface_bounds: Rect {
                x: 100,
                y: 100,
                width: 60,
                height: 60,
            },
            ..Default::default()
        };
        c.update_target_avoidance(Some(Rect {
            x: 120,
            y: 120,
            width: 40,
            height: 30,
        }));
        assert!(c.temporarily_hidden);
        c.update_target_avoidance(Some(Rect {
            x: 500,
            y: 500,
            width: 40,
            height: 30,
        }));
        assert!(!c.temporarily_hidden);
    }

    #[test]
    fn orb_position_round_trips_through_preferences_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ui_state.json");
        let mut c = SurfaceController::default();
        c.set_orb_position(1420, 780);
        c.prefs.save_to(&path).unwrap();
        let loaded = UiPreferences::load_from(&path);
        assert_eq!(loaded.orb_x, Some(1420));
        assert_eq!(loaded.orb_y, Some(780));
    }

    #[test]
    fn cursor_hides_immediately_when_paused_or_stopped() {
        let mut c = SurfaceController::default();
        c.sync_from_session(SessionState::Running, false, "clicking");
        c.publish_cursor(300, 400, true, false, 1.5);
        assert!(crate::overlay::hud_snapshot::aries_cursor().is_some());

        c.sync_from_session(SessionState::Paused, false, "user took over");
        assert!(crate::overlay::hud_snapshot::aries_cursor().is_none());
    }

    #[test]
    fn takeover_auto_resume_waits_3s_and_blocks_on_window_change_hover_confirm_or_stop() {
        let t0 = std::time::Instant::now();
        let mut ar = TakeoverAutoResume::default();
        ar.on_takeover(Some(42), t0);
        // Too early (2s)
        assert!(!ar.can_auto_resume(
            t0 + std::time::Duration::from_secs(2),
            Some(42),
            false,
            false
        ));
        // Exactly 3s, same window, not on Aries, no pending confirm -> resumes!
        assert!(ar.can_auto_resume(
            t0 + std::time::Duration::from_secs(3),
            Some(42),
            false,
            false
        ));
        // Different window -> waits for manual Resume
        assert!(!ar.can_auto_resume(
            t0 + std::time::Duration::from_secs(5),
            Some(99),
            false,
            false
        ));
        // Pointer on Aries -> waits for manual Resume
        assert!(!ar.can_auto_resume(
            t0 + std::time::Duration::from_secs(5),
            Some(42),
            true,
            false
        ));
        // Pending confirmation -> never auto-resumes or approves
        assert!(!ar.can_auto_resume(
            t0 + std::time::Duration::from_secs(5),
            Some(42),
            false,
            true
        ));
        // Stopped task -> never auto-resumes
        ar.on_stop();
        assert!(!ar.can_auto_resume(
            t0 + std::time::Duration::from_secs(10),
            Some(42),
            false,
            false
        ));
    }

    #[test]
    fn mic_state_maps_exact_color_tokens_and_shares_single_source() {
        assert_eq!(MicState::Off.color_hex(), "#6B7280");
        assert_eq!(MicState::Listening.color_hex(), "#247BCB");
        assert_eq!(MicState::Transcribing.color_hex(), "#06B6D4");
        assert_eq!(MicState::Thinking.color_hex(), "#7C3AED");
        assert_eq!(MicState::Asking.color_hex(), "#D97706");
        assert_eq!(MicState::Speaking.color_hex(), "#0EA5E9");
        assert_eq!(MicState::Done.color_hex(), "#16A34A");
        assert_eq!(MicState::Error.color_hex(), "#EF4444");

        let shared = SharedMicState::new(MicState::Off);
        let orb_view = shared.clone();
        let pill_view = shared.clone();
        let main_view = shared.clone();

        orb_view.set(MicState::Listening);
        assert_eq!(pill_view.get(), MicState::Listening);
        assert_eq!(main_view.get(), MicState::Listening);
        assert!(MicState::Listening.is_wave_active());

        pill_view.set(MicState::Transcribing);
        assert_eq!(orb_view.get(), MicState::Transcribing);
        assert!(MicState::Transcribing.is_wave_active());

        pill_view.set(MicState::Thinking);
        assert_eq!(orb_view.get(), MicState::Thinking);
        assert_eq!(main_view.get(), MicState::Thinking);
        assert!(MicState::Thinking.is_wave_active());

        main_view.set(MicState::Asking);
        assert_eq!(orb_view.get(), MicState::Asking);
        assert_eq!(pill_view.get(), MicState::Asking);
        assert!(!MicState::Asking.is_wave_active());

        orb_view.set(MicState::Speaking);
        assert_eq!(main_view.get(), MicState::Speaking);
        assert!(MicState::Speaking.is_wave_active());

        orb_view.set(MicState::Done);
        assert_eq!(pill_view.get(), MicState::Done);
        assert!(!MicState::Done.is_active());
        assert!(!MicState::Done.is_wave_active());

        main_view.set(MicState::Error);
        assert_eq!(orb_view.get(), MicState::Error);
        assert!(!MicState::Error.is_active());
        assert!(!MicState::Error.is_wave_active());
    }

    #[test]
    fn ui_preferences_defaults_silence_duration_to_600ms() {
        assert_eq!(UiPreferences::default().silence_duration_ms, 600);
    }

    #[test]
    fn model_selection_enforces_single_global_choice_toggle_deselect_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ui_state.json");

        // Fresh default has no model selected and never defaults to ChatGPT or Gemini.
        let mut prefs = UiPreferences::default();
        assert!(!prefs.has_active_model());
        assert_eq!(prefs.active_selection(), None);
        assert!(!prefs.use_chatgpt_plan);

        // Select Gemini -> active globally, ChatGPT plan false.
        assert!(prefs.toggle_model("gemini", "gemini-3.5-flash-lite"));
        assert_eq!(
            prefs.active_selection(),
            Some(("gemini", "gemini-3.5-flash-lite"))
        );
        assert!(prefs.is_provider_active("gemini"));
        assert!(!prefs.is_provider_active("chatgpt"));
        assert!(!prefs.use_chatgpt_plan);

        // Switch to ChatGPT -> replaces Gemini globally, sets use_chatgpt_plan true.
        assert!(prefs.toggle_model("chatgpt", "gpt-6-luna"));
        assert_eq!(prefs.active_selection(), Some(("chatgpt", "gpt-6-luna")));
        assert!(!prefs.is_provider_active("gemini"));
        assert!(prefs.is_provider_active("chatgpt"));
        assert!(prefs.use_chatgpt_plan);

        // Switch to OpenAI -> replaces ChatGPT globally and clears use_chatgpt_plan.
        assert!(prefs.toggle_model("openai", "gpt-4.1"));
        assert_eq!(prefs.active_selection(), Some(("openai", "gpt-4.1")));
        assert!(!prefs.is_provider_active("chatgpt"));
        assert!(!prefs.use_chatgpt_plan);
        prefs.save_to(&path).unwrap();
        let reloaded = UiPreferences::load_from(&path);
        assert_eq!(reloaded.active_selection(), Some(("openai", "gpt-4.1")));
        assert!(!reloaded.use_chatgpt_plan);

        // Clicking currently selected model again deselects it -> None, persisted across restart.
        assert!(!prefs.toggle_model("openai", "gpt-4.1"));
        assert_eq!(prefs.active_selection(), None);
        assert!(!prefs.has_active_model());
        assert!(!prefs.use_chatgpt_plan);
        prefs.save_to(&path).unwrap();
        let reloaded_none = UiPreferences::load_from(&path);
        assert_eq!(reloaded_none.active_provider, None);
        assert_eq!(reloaded_none.active_model, None);
        assert!(!reloaded_none.use_chatgpt_plan);
        assert!(!reloaded_none.has_active_model());
    }

    #[test]
    fn load_from_normalizes_legacy_stale_chatgpt_flag_and_orphan_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ui_state.json");

        // Exact bug shape observed in real ui_state.json: gemini_live + use_chatgpt_plan=true.
        std::fs::write(
            &path,
            r#"{"orb_x":null,"orb_y":null,"active_provider":"gemini_live","active_model":"gemini-live-1","use_chatgpt_plan":true}"#,
        )
        .unwrap();
        let p = UiPreferences::load_from(&path);
        assert_eq!(p.active_selection(), Some(("gemini_live", "gemini-live-1")));
        assert!(
            !p.use_chatgpt_plan,
            "stale use_chatgpt_plan must be cleared when another provider is active"
        );

        // No active_provider but stale active_model and use_chatgpt_plan=true -> all cleared.
        std::fs::write(
            &path,
            r#"{"orb_x":null,"orb_y":null,"active_provider":"   ","active_model":"gpt-6-luna","use_chatgpt_plan":true}"#,
        )
        .unwrap();
        let p2 = UiPreferences::load_from(&path);
        assert_eq!(p2.active_provider, None);
        assert_eq!(p2.active_model, None);
        assert!(!p2.use_chatgpt_plan);

        // Select empty string clears cleanly.
        let mut p3 = UiPreferences::default();
        assert!(p3.select_model("chatgpt", "gpt-6-luna"));
        assert!(!p3.select_model("chatgpt", "  "));
        assert_eq!(p3.active_selection(), None);
        assert!(!p3.use_chatgpt_plan);
    }
}
