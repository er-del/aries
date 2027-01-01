//! Pure-Rust state machine for the cancelable "Ask First" action timer ring.
//!
//! Matches the Aries launch film palette:
//! - Cobalt blue `#247BCB` (idle action button)
//! - Deep blue   `#084886` (radial progress ring & active button fill)
//! - Ice blue    `#B9DBFF` (tooltip border & `Esc` hint)
//! - Cloud white `#F7FAFF` (primary text)
//! - Ink dark    `#0E1A2B` (floating tooltip surface)

use std::time::{Duration, Instant};

use crate::desktop::Rect;

/// Default hold duration before a send/upload/attach/share action fires (ms).
pub const DEFAULT_ACTION_TIMER_MS: u64 = 2_000;
/// Minimum configurable delay (ms).
pub const MIN_ACTION_TIMER_MS: u64 = 500;
/// Maximum configurable delay (ms).
pub const MAX_ACTION_TIMER_MS: u64 = 10_000;

/// Launch film palette constants (hex strings for UI & diagnostics).
pub const FILM_COBALT_BLUE: &str = "#247BCB";
pub const FILM_DEEP_BLUE: &str = "#084886";
pub const FILM_ICE_BLUE: &str = "#B9DBFF";
pub const FILM_CLOUD_WHITE: &str = "#F7FAFF";
pub const FILM_INK_DARK: &str = "#0E1A2B";

/// How a pending action countdown was cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    Escape,
    ButtonClick,
    VoicePhrase,
    TargetChanged,
    WindowHidden,
}

/// Outcome of advancing [`ActionTimer::tick`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimerTick {
    Idle,
    Pending { progress: f32, sweep_rad: f32 },
    Confirmed,
}

/// Returns true when a spoken/transcribed phrase should immediately abort an
/// active action countdown (`"Wait. Not yet."`, `"Cancel"`, `"Stop"`, etc.).
pub fn is_voice_cancel_phrase(raw: &str) -> bool {
    let cleaned: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect();
    let norm = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    matches!(
        norm.as_str(),
        "wait"
            | "not yet"
            | "wait not yet"
            | "cancel"
            | "cancel that"
            | "cancel it"
            | "stop"
            | "stop that"
            | "hold on"
            | "abort"
            | "never mind"
            | "no"
    )
}

/// Compute the radial sweep angle (radians) starting at 12 o'clock (`-PI / 2`).
pub fn sweep_angle_rad(progress: f32) -> f32 {
    let p = progress.clamp(0.0, 1.0);
    p * std::f32::consts::TAU
}

/// Radial ring arc start angle (12 o'clock in standard screen coordinates).
pub const RING_START_ANGLE_RAD: f32 = -std::f32::consts::FRAC_PI_2;

/// Pure-Rust controller for a single cancelable confirmation countdown.
#[derive(Clone, Debug)]
pub struct ActionTimer {
    pub enabled: bool,
    pub duration: Duration,
    pub prompt: String,
    started_at: Option<Instant>,
    pub last_cancel: Option<CancelReason>,
    pub announcement: String,
}

impl Default for ActionTimer {
    fn default() -> Self {
        Self::new(true, DEFAULT_ACTION_TIMER_MS, "Send this?")
    }
}

impl ActionTimer {
    pub fn new(enabled: bool, duration_ms: u64, prompt: impl Into<String>) -> Self {
        let clamped = duration_ms.clamp(MIN_ACTION_TIMER_MS, MAX_ACTION_TIMER_MS);
        Self {
            enabled,
            duration: Duration::from_millis(clamped),
            prompt: prompt.into(),
            started_at: None,
            last_cancel: None,
            announcement: String::new(),
        }
    }

    pub fn is_pending(&self) -> bool {
        self.started_at.is_some()
    }

    /// Start the countdown, or cancel if one is already running (clicking again aborts).
    /// Returns `TimerTick::Confirmed` immediately when the timer feature is disabled.
    pub fn trigger(&mut self, now: Instant) -> TimerTick {
        if !self.enabled {
            self.announcement = "Action confirmed.".into();
            return TimerTick::Confirmed;
        }
        if self.started_at.is_some() {
            self.cancel(CancelReason::ButtonClick);
            return TimerTick::Idle;
        }
        self.last_cancel = None;
        self.started_at = Some(now);
        self.announcement = format!("{} Press Escape or click Cancel to abort.", self.prompt);
        TimerTick::Pending {
            progress: 0.0,
            sweep_rad: 0.0,
        }
    }

    /// Advance the active countdown. Only returns [`TimerTick::Confirmed`] once
    /// progress reaches 100% uninterrupted.
    pub fn tick(&mut self, now: Instant) -> TimerTick {
        let Some(start) = self.started_at else {
            return TimerTick::Idle;
        };
        let total = self.duration.as_secs_f32().max(0.001);
        let progress = (now.saturating_duration_since(start).as_secs_f32() / total).clamp(0.0, 1.0);
        if progress >= 1.0 {
            self.started_at = None;
            self.announcement = "Action confirmed.".into();
            return TimerTick::Confirmed;
        }
        TimerTick::Pending {
            progress,
            sweep_rad: sweep_angle_rad(progress),
        }
    }

    /// Abort any active countdown immediately and emit a calm accessible announcement.
    pub fn cancel(&mut self, reason: CancelReason) -> bool {
        if self.started_at.take().is_none() {
            return false;
        }
        self.last_cancel = Some(reason);
        self.announcement = match reason {
            CancelReason::Escape => "Action cancelled (Escape).".into(),
            CancelReason::ButtonClick => "Action cancelled.".into(),
            CancelReason::VoicePhrase => "Action cancelled by voice.".into(),
            CancelReason::TargetChanged => {
                "Action cancelled because the target window changed.".into()
            }
            CancelReason::WindowHidden => "Action cancelled.".into(),
        };
        true
    }

    /// Handle a voice transcript while the ring is counting down.
    pub fn handle_voice_text(&mut self, transcript: &str) -> bool {
        if self.is_pending() && is_voice_cancel_phrase(transcript) {
            return self.cancel(CancelReason::VoicePhrase);
        }
        false
    }
}

/// Snapshot of the target control captured when a 2-second wait ring begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetSnapshot {
    pub hwnd: isize,
    pub rect: Rect,
    pub label: String,
}

/// 2-second cancelable wait ring bound to a specific [`TargetSnapshot`].
/// If the target window, bounds, or label change at any point before completion,
/// the ring aborts immediately and reports `"Target changed"`.
#[derive(Clone, Debug)]
pub struct WaitRing {
    pub timer: ActionTimer,
    target: Option<TargetSnapshot>,
}

impl WaitRing {
    pub fn new(duration_ms: u64) -> Self {
        Self {
            timer: ActionTimer::new(true, duration_ms, "Sending…"),
            target: None,
        }
    }

    pub fn target(&self) -> Option<&TargetSnapshot> {
        self.target.as_ref()
    }

    pub fn start(&mut self, snapshot: TargetSnapshot, now: Instant) -> TimerTick {
        self.timer.prompt = format!("Sending to {}…", snapshot.label);
        self.target = Some(snapshot);
        self.timer.trigger(now)
    }

    pub fn tick(&mut self, current: &TargetSnapshot, now: Instant) -> TimerTick {
        let Some(expected) = &self.target else {
            return TimerTick::Idle;
        };
        if expected != current {
            self.timer.cancel(CancelReason::TargetChanged);
            self.timer.announcement = "Target changed".into();
            self.target = None;
            return TimerTick::Idle;
        }
        let result = self.timer.tick(now);
        if matches!(result, TimerTick::Confirmed) {
            self.target = None;
        }
        result
    }

    pub fn cancel(&mut self, reason: CancelReason) -> bool {
        self.target = None;
        self.timer.cancel(reason)
    }

    pub fn handle_voice_text(&mut self, transcript: &str) -> bool {
        if self.timer.handle_voice_text(transcript) {
            self.target = None;
            return true;
        }
        false
    }
}

/// Decision state for a Yes/No confirmation bubble (timeout always defaults to No).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YesNoDecision {
    Pending,
    Yes,
    No,
    TimedOutNo,
}

/// Compact Yes/No confirmation state displaying the real target name.
/// Timeout always resolves to [`YesNoDecision::TimedOutNo`].
#[derive(Clone, Debug)]
pub struct YesNoBubble {
    pub target_name: String,
    pub timeout: Duration,
    started_at: Instant,
    decision: YesNoDecision,
}

impl YesNoBubble {
    pub fn new(target_name: impl Into<String>, timeout: Duration, now: Instant) -> Self {
        Self {
            target_name: target_name.into(),
            timeout,
            started_at: now,
            decision: YesNoDecision::Pending,
        }
    }

    pub fn decision(&self) -> YesNoDecision {
        self.decision
    }

    pub fn tick(&mut self, now: Instant) -> YesNoDecision {
        if self.decision == YesNoDecision::Pending
            && now.saturating_duration_since(self.started_at) >= self.timeout
        {
            self.decision = YesNoDecision::TimedOutNo;
        }
        self.decision
    }

    /// Only allow Yes when physical input attestation succeeded.
    pub fn approve(&mut self, physical_verified: bool) -> YesNoDecision {
        if self.decision == YesNoDecision::Pending && physical_verified {
            self.decision = YesNoDecision::Yes;
        }
        self.decision
    }

    pub fn deny(&mut self) -> YesNoDecision {
        if self.decision == YesNoDecision::Pending {
            self.decision = YesNoDecision::No;
        }
        self.decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirms_only_at_100_percent_uninterrupted() {
        let t0 = Instant::now();
        let mut timer = ActionTimer::new(true, 2_250, "Send this?");
        assert_eq!(
            timer.trigger(t0),
            TimerTick::Pending {
                progress: 0.0,
                sweep_rad: 0.0,
            }
        );
        assert!(timer.announcement.contains("Send this?"));
        assert!(matches!(
            timer.tick(t0 + Duration::from_millis(1_125)),
            TimerTick::Pending { progress, .. } if (progress - 0.5).abs() < 0.01
        ));
        let tick = timer.tick(t0 + Duration::from_millis(2_249));
        let expected = 2_249.0_f32 / 2_250.0_f32;
        assert!(matches!(
            tick,
            TimerTick::Pending { progress, sweep_rad }
                if (progress - expected).abs() < 1e-6
                    && (sweep_rad - sweep_angle_rad(expected)).abs() < 1e-5
        ));
        assert_eq!(
            timer.tick(t0 + Duration::from_millis(2_250)),
            TimerTick::Confirmed
        );
        assert!(!timer.is_pending());
    }

    #[test]
    fn cancels_on_second_click_escape_and_voice_phrase() {
        let t0 = Instant::now();
        let mut timer = ActionTimer::new(true, 2_250, "Send this?");
        timer.trigger(t0);
        // Second click cancels immediately.
        assert_eq!(
            timer.trigger(t0 + Duration::from_millis(100)),
            TimerTick::Idle
        );
        assert_eq!(timer.last_cancel, Some(CancelReason::ButtonClick));
        assert!(!timer.is_pending());

        // Escape cancels.
        timer.trigger(t0);
        assert!(timer.cancel(CancelReason::Escape));
        assert_eq!(timer.last_cancel, Some(CancelReason::Escape));
        assert_eq!(timer.tick(t0 + Duration::from_secs(5)), TimerTick::Idle);

        // Voice phrase cancels.
        timer.trigger(t0);
        assert!(is_voice_cancel_phrase("Wait. Not yet."));
        assert!(is_voice_cancel_phrase("Cancel"));
        assert!(is_voice_cancel_phrase("Stop!"));
        assert!(!is_voice_cancel_phrase("send it now"));
        assert!(timer.handle_voice_text("Wait. Not yet."));
        assert_eq!(timer.last_cancel, Some(CancelReason::VoicePhrase));
    }

    #[test]
    fn disabled_timer_confirms_immediately() {
        let mut timer = ActionTimer::new(false, 2_250, "Send this?");
        assert_eq!(timer.trigger(Instant::now()), TimerTick::Confirmed);
    }

    #[test]
    fn default_action_timer_is_2000_ms() {
        assert_eq!(DEFAULT_ACTION_TIMER_MS, 2_000);
        assert_eq!(
            ActionTimer::default().duration,
            Duration::from_millis(2_000)
        );
    }

    #[test]
    fn wait_ring_aborts_if_target_changes() {
        let t0 = Instant::now();
        let snap = TargetSnapshot {
            hwnd: 0x1234,
            rect: Rect {
                x: 100,
                y: 200,
                width: 80,
                height: 36,
            },
            label: "Send".into(),
        };

        // Label change at 1500 ms aborts immediately.
        let mut ring = WaitRing::new(DEFAULT_ACTION_TIMER_MS);
        assert!(matches!(
            ring.start(snap.clone(), t0),
            TimerTick::Pending { .. }
        ));
        let mut changed_label = snap.clone();
        changed_label.label = "Delete".into();
        assert_eq!(
            ring.tick(&changed_label, t0 + Duration::from_millis(1_500)),
            TimerTick::Idle
        );
        assert_eq!(ring.timer.last_cancel, Some(CancelReason::TargetChanged));
        assert_eq!(ring.timer.announcement, "Target changed");

        // Rect change aborts immediately.
        let mut ring = WaitRing::new(DEFAULT_ACTION_TIMER_MS);
        ring.start(snap.clone(), t0);
        let mut changed_rect = snap.clone();
        changed_rect.rect.x += 20;
        assert_eq!(
            ring.tick(&changed_rect, t0 + Duration::from_millis(1_500)),
            TimerTick::Idle
        );
        assert_eq!(ring.timer.last_cancel, Some(CancelReason::TargetChanged));

        // HWND change aborts immediately.
        let mut ring = WaitRing::new(DEFAULT_ACTION_TIMER_MS);
        ring.start(snap.clone(), t0);
        let mut changed_hwnd = snap.clone();
        changed_hwnd.hwnd = 0x5678;
        assert_eq!(
            ring.tick(&changed_hwnd, t0 + Duration::from_millis(1_500)),
            TimerTick::Idle
        );
        assert_eq!(ring.timer.last_cancel, Some(CancelReason::TargetChanged));

        // Esc / voice stop / button cancel all abort immediately.
        let mut ring = WaitRing::new(DEFAULT_ACTION_TIMER_MS);
        ring.start(snap.clone(), t0);
        assert!(ring.cancel(CancelReason::Escape));
        assert_eq!(ring.timer.last_cancel, Some(CancelReason::Escape));

        let mut ring = WaitRing::new(DEFAULT_ACTION_TIMER_MS);
        ring.start(snap.clone(), t0);
        assert!(ring.handle_voice_text("stop"));
        assert_eq!(ring.timer.last_cancel, Some(CancelReason::VoicePhrase));

        // Yes/No bubble timeout defaults to No and preserves real target name.
        let mut yn = YesNoBubble::new("Delete report.pdf", Duration::from_millis(100), t0);
        assert_eq!(yn.target_name, "Delete report.pdf");
        assert_eq!(yn.approve(false), YesNoDecision::Pending);
        assert_eq!(
            yn.tick(t0 + Duration::from_millis(100)),
            YesNoDecision::TimedOutNo
        );
    }
}
