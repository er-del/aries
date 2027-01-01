//! Unified voice session state machine and stage-by-stage diagnostic tracing.
//!
//! Covers the full turn lifecycle: `Idle -> Listening -> Transcribing -> Thinking -> Speaking -> Idle`
//! with per-stage timeouts, cancellation, barge-in, and guaranteed recovery to `Idle` after any error.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Voice pipeline stages used for structured diagnostic logging (`target: "aries::voice"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceStage {
    Mic,
    Vad,
    Stt,
    Brain,
    Tts,
    Playback,
}

impl VoiceStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mic => "mic",
            Self::Vad => "vad",
            Self::Stt => "stt",
            Self::Brain => "brain",
            Self::Tts => "tts",
            Self::Playback => "playback",
        }
    }
}

/// Emit a secret-redacted voice pipeline stage log under `target: "aries::voice"`.
/// Logs at `info!` when `ARIES_VOICE_DEBUG=1`, otherwise `debug!`.
pub fn log_voice_stage(stage: VoiceStage, state: VoiceSessionState, detail: &str) {
    let safe = crate::privacy_shield::redact_secrets(detail);
    if crate::models::speech::voice_debug_enabled() {
        tracing::info!(
            target: "aries::voice",
            stage = stage.as_str(),
            state = state.as_str(),
            detail = %safe,
            "voice_stage"
        );
    } else {
        tracing::debug!(
            target: "aries::voice",
            stage = stage.as_str(),
            state = state.as_str(),
            detail = %safe,
            "voice_stage"
        );
    }
}

/// Single authoritative lifecycle state for a voice session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceSessionState {
    #[default]
    Idle,
    Listening,
    Transcribing,
    Thinking,
    Speaking,
}

impl VoiceSessionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Listening => "listening",
            Self::Transcribing => "transcribing",
            Self::Thinking => "thinking",
            Self::Speaking => "speaking",
        }
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Per-stage upper bounds so a stuck backend can never freeze the voice session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceStageTimeouts {
    pub listening: Duration,
    pub transcribing: Duration,
    pub thinking: Duration,
    pub speaking: Duration,
}

impl Default for VoiceStageTimeouts {
    fn default() -> Self {
        Self {
            listening: Duration::from_secs(30),
            transcribing: Duration::from_secs(20),
            thinking: Duration::from_secs(45),
            speaking: Duration::from_secs(60),
        }
    }
}

impl VoiceStageTimeouts {
    pub fn for_state(self, state: VoiceSessionState) -> Option<Duration> {
        match state {
            VoiceSessionState::Idle => None,
            VoiceSessionState::Listening => Some(self.listening),
            VoiceSessionState::Transcribing => Some(self.transcribing),
            VoiceSessionState::Thinking => Some(self.thinking),
            VoiceSessionState::Speaking => Some(self.speaking),
        }
    }
}

/// Events driving [`VoiceSessionMachine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceSessionEvent {
    StartListening,
    SpeechEnded,
    TranscriptReady,
    ReplyReady { has_audio: bool },
    PlaybackFinished,
    BargeIn,
    Cancel,
    Error { stage: VoiceStage, message: String },
    Tick,
}

/// Side effects emitted by [`VoiceSessionMachine::handle_at`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceSessionEffect {
    StopCapture,
    CancelStt,
    CancelBrain,
    StopPlayback,
    BeginListening,
    ReportError { stage: VoiceStage, message: String },
}

/// Pure, deterministic voice session state machine with timeouts, cancel,
/// barge-in, and guaranteed recovery to `Idle` on any error.
#[derive(Clone, Debug)]
pub struct VoiceSessionMachine {
    state: VoiceSessionState,
    entered_at: Option<Instant>,
    timeouts: VoiceStageTimeouts,
    last_error: Option<(VoiceStage, String)>,
}

impl Default for VoiceSessionMachine {
    fn default() -> Self {
        Self::new(VoiceStageTimeouts::default())
    }
}

impl VoiceSessionMachine {
    pub fn new(timeouts: VoiceStageTimeouts) -> Self {
        Self {
            state: VoiceSessionState::Idle,
            entered_at: None,
            timeouts,
            last_error: None,
        }
    }

    pub fn state(&self) -> VoiceSessionState {
        self.state
    }

    pub fn last_error(&self) -> Option<(VoiceStage, &str)> {
        self.last_error
            .as_ref()
            .map(|(stage, msg)| (*stage, msg.as_str()))
    }

    fn transition(&mut self, next: VoiceSessionState, now: Instant) {
        self.state = next;
        self.entered_at = if next == VoiceSessionState::Idle {
            None
        } else {
            Some(now)
        };
    }

    pub fn handle(&mut self, event: VoiceSessionEvent) -> Vec<VoiceSessionEffect> {
        self.handle_at(event, Instant::now())
    }

    pub fn handle_at(&mut self, event: VoiceSessionEvent, now: Instant) -> Vec<VoiceSessionEffect> {
        let mut effects = Vec::new();
        match event {
            VoiceSessionEvent::StartListening => {
                if self.state == VoiceSessionState::Idle {
                    self.last_error = None;
                    self.transition(VoiceSessionState::Listening, now);
                    effects.push(VoiceSessionEffect::BeginListening);
                    log_voice_stage(VoiceStage::Mic, self.state, "start_listening");
                }
            }
            VoiceSessionEvent::SpeechEnded => {
                if self.state == VoiceSessionState::Listening {
                    self.transition(VoiceSessionState::Transcribing, now);
                    effects.push(VoiceSessionEffect::StopCapture);
                    log_voice_stage(VoiceStage::Vad, self.state, "speech_ended");
                }
            }
            VoiceSessionEvent::TranscriptReady => {
                if self.state == VoiceSessionState::Transcribing {
                    self.transition(VoiceSessionState::Thinking, now);
                    log_voice_stage(VoiceStage::Stt, self.state, "transcript_ready");
                }
            }
            VoiceSessionEvent::ReplyReady { has_audio } => {
                if self.state == VoiceSessionState::Thinking {
                    if has_audio {
                        self.transition(VoiceSessionState::Speaking, now);
                        log_voice_stage(VoiceStage::Brain, self.state, "reply_ready_with_audio");
                    } else {
                        self.transition(VoiceSessionState::Idle, now);
                        log_voice_stage(VoiceStage::Brain, self.state, "reply_ready_text_only");
                    }
                }
            }
            VoiceSessionEvent::PlaybackFinished => {
                if self.state == VoiceSessionState::Speaking {
                    self.transition(VoiceSessionState::Idle, now);
                    log_voice_stage(VoiceStage::Playback, self.state, "playback_finished");
                }
            }
            VoiceSessionEvent::BargeIn => {
                if self.state == VoiceSessionState::Speaking {
                    self.last_error = None;
                    effects.push(VoiceSessionEffect::StopPlayback);
                    self.transition(VoiceSessionState::Listening, now);
                    effects.push(VoiceSessionEffect::BeginListening);
                    log_voice_stage(VoiceStage::Playback, self.state, "barge_in");
                }
            }
            VoiceSessionEvent::Cancel => {
                self.abort_to_idle(&mut effects, now);
                log_voice_stage(VoiceStage::Mic, self.state, "cancelled");
            }
            VoiceSessionEvent::Error { stage, message } => {
                let safe = crate::privacy_shield::redact_secrets(&message);
                self.abort_to_idle(&mut effects, now);
                self.last_error = Some((stage, safe.clone()));
                log_voice_stage(stage, self.state, &safe);
                effects.push(VoiceSessionEffect::ReportError {
                    stage,
                    message: safe,
                });
            }
            VoiceSessionEvent::Tick => {
                if let (Some(entered), Some(limit)) =
                    (self.entered_at, self.timeouts.for_state(self.state))
                    && now.saturating_duration_since(entered) >= limit
                {
                    let stage = match self.state {
                        VoiceSessionState::Listening => VoiceStage::Mic,
                        VoiceSessionState::Transcribing => VoiceStage::Stt,
                        VoiceSessionState::Thinking => VoiceStage::Brain,
                        VoiceSessionState::Speaking => VoiceStage::Playback,
                        VoiceSessionState::Idle => return effects,
                    };
                    let message = format!(
                        "{} stage timed out after {}s",
                        stage.as_str(),
                        limit.as_secs()
                    );
                    self.abort_to_idle(&mut effects, now);
                    self.last_error = Some((stage, message.clone()));
                    log_voice_stage(stage, self.state, &message);
                    effects.push(VoiceSessionEffect::ReportError { stage, message });
                }
            }
        }
        effects
    }

    fn abort_to_idle(&mut self, effects: &mut Vec<VoiceSessionEffect>, now: Instant) {
        match self.state {
            VoiceSessionState::Idle => {}
            VoiceSessionState::Listening => effects.push(VoiceSessionEffect::StopCapture),
            VoiceSessionState::Transcribing => effects.push(VoiceSessionEffect::CancelStt),
            VoiceSessionState::Thinking => effects.push(VoiceSessionEffect::CancelBrain),
            VoiceSessionState::Speaking => effects.push(VoiceSessionEffect::StopPlayback),
        }
        self.transition(VoiceSessionState::Idle, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_completes_full_voice_turn() {
        let t0 = Instant::now();
        let mut m = VoiceSessionMachine::default();
        assert_eq!(m.state(), VoiceSessionState::Idle);

        let fx = m.handle_at(VoiceSessionEvent::StartListening, t0);
        assert_eq!(fx, vec![VoiceSessionEffect::BeginListening]);
        assert_eq!(m.state(), VoiceSessionState::Listening);

        let fx = m.handle_at(VoiceSessionEvent::SpeechEnded, t0 + Duration::from_secs(1));
        assert_eq!(fx, vec![VoiceSessionEffect::StopCapture]);
        assert_eq!(m.state(), VoiceSessionState::Transcribing);

        let fx = m.handle_at(
            VoiceSessionEvent::TranscriptReady,
            t0 + Duration::from_secs(2),
        );
        assert!(fx.is_empty());
        assert_eq!(m.state(), VoiceSessionState::Thinking);

        let fx = m.handle_at(
            VoiceSessionEvent::ReplyReady { has_audio: true },
            t0 + Duration::from_secs(3),
        );
        assert!(fx.is_empty());
        assert_eq!(m.state(), VoiceSessionState::Speaking);

        let fx = m.handle_at(
            VoiceSessionEvent::PlaybackFinished,
            t0 + Duration::from_secs(4),
        );
        assert!(fx.is_empty());
        assert_eq!(m.state(), VoiceSessionState::Idle);
    }

    #[test]
    fn barge_in_stops_playback_and_resumes_listening() {
        let t0 = Instant::now();
        let mut m = VoiceSessionMachine::default();
        m.handle_at(VoiceSessionEvent::StartListening, t0);
        m.handle_at(VoiceSessionEvent::SpeechEnded, t0);
        m.handle_at(VoiceSessionEvent::TranscriptReady, t0);
        m.handle_at(VoiceSessionEvent::ReplyReady { has_audio: true }, t0);
        assert_eq!(m.state(), VoiceSessionState::Speaking);

        let fx = m.handle_at(VoiceSessionEvent::BargeIn, t0 + Duration::from_millis(200));
        assert_eq!(
            fx,
            vec![
                VoiceSessionEffect::StopPlayback,
                VoiceSessionEffect::BeginListening
            ]
        );
        assert_eq!(m.state(), VoiceSessionState::Listening);
    }

    #[test]
    fn error_and_timeout_always_recover_to_idle_and_cancel_active_stage() {
        let t0 = Instant::now();
        let mut m = VoiceSessionMachine::new(VoiceStageTimeouts {
            listening: Duration::from_secs(5),
            transcribing: Duration::from_secs(3),
            thinking: Duration::from_secs(10),
            speaking: Duration::from_secs(15),
        });

        m.handle_at(VoiceSessionEvent::StartListening, t0);
        m.handle_at(VoiceSessionEvent::SpeechEnded, t0);
        let fx = m.handle_at(VoiceSessionEvent::Tick, t0 + Duration::from_secs(3));
        assert_eq!(m.state(), VoiceSessionState::Idle);
        assert_eq!(fx[0], VoiceSessionEffect::CancelStt);
        assert!(matches!(
            &fx[1],
            VoiceSessionEffect::ReportError {
                stage: VoiceStage::Stt,
                ..
            }
        ));

        m.handle_at(
            VoiceSessionEvent::StartListening,
            t0 + Duration::from_secs(4),
        );
        let fx = m.handle_at(
            VoiceSessionEvent::Error {
                stage: VoiceStage::Mic,
                message: "device lost sk-1234567890abcdefghijklmnop".into(),
            },
            t0 + Duration::from_secs(5),
        );
        assert_eq!(m.state(), VoiceSessionState::Idle);
        assert_eq!(fx[0], VoiceSessionEffect::StopCapture);
        assert!(
            !m.last_error()
                .unwrap()
                .1
                .contains("sk-1234567890abcdefghijklmnop")
        );
    }
}
