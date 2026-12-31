//! Deterministic voice turn state machine and barge-in policy.
//!
//! Only finalized, committed utterances may produce a [`CommittedUtterance`]
//! envelope for `Host`/`Owner`. Speculative previews are redacted for display
//! only and never produce control submissions.

use crate::context::UntrustedText;

/// Lifecycle state for a single local voice turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpeechTurnState {
    #[default]
    Idle,
    Armed,
    Listening,
    Endpointing,
    Muted,
    BargeIn,
    Held,
    Stopped,
}

/// External and acoustic events fed into [`TurnPolicy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechTurnEvent {
    Wake,
    SpeechStarted,
    PreviewTranscript(String),
    SilenceDetected,
    SpeechResumed,
    CommittedTranscript(String),
    SpeechEnded,
    PlaybackStarted,
    PlaybackInterrupted,
    PlaybackFinished,
    Mute,
    Unmute,
    Hold,
    Resume,
    PhysicalStop,
    Reset,
}

/// Finalized utterance wrapped in a redacted transcript provenance envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedUtterance {
    generation: u64,
    envelope: UntrustedText,
}

impl CommittedUtterance {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn raw_redacted(&self) -> &str {
        &self.envelope.text
    }

    pub fn as_untrusted(&self) -> &UntrustedText {
        &self.envelope
    }

    pub fn into_untrusted(self) -> UntrustedText {
        self.envelope
    }

    pub fn to_envelope_prompt(&self) -> String {
        self.envelope.render()
    }
}

/// Pure side-effect commands emitted by [`TurnPolicy::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechTurnAction {
    FlushPlayback,
    ClearPreview,
    CancelUncommitted,
    BeginCapture,
    SuppressCapture,
    EmitPreview(String),
    CommitUtterance(CommittedUtterance),
    PhysicalStopPreempt,
}

/// Configuration knobs for [`TurnPolicy`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnPolicyConfig {
    /// When `true`, speech onset from `Idle` is ignored until `Wake` arrives.
    pub wake_required: bool,
}

/// Deterministic state machine governing wake, capture, endpointing, mute,
/// barge-in, hold/resume, and physical-stop preemption.
#[derive(Clone, Debug)]
pub struct TurnPolicy {
    config: TurnPolicyConfig,
    state: SpeechTurnState,
    muted: bool,
    held: bool,
    playback_active: bool,
    wake_armed: bool,
    uncommitted_preview: Option<String>,
    generation: u64,
}

impl Default for TurnPolicy {
    fn default() -> Self {
        Self::new(TurnPolicyConfig::default())
    }
}

impl TurnPolicy {
    pub fn new(config: TurnPolicyConfig) -> Self {
        Self {
            config,
            state: SpeechTurnState::Idle,
            muted: false,
            held: false,
            playback_active: false,
            wake_armed: false,
            uncommitted_preview: None,
            generation: 0,
        }
    }

    pub fn state(&self) -> SpeechTurnState {
        self.state
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    pub fn is_playback_active(&self) -> bool {
        self.playback_active
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn uncommitted_preview(&self) -> Option<&str> {
        self.uncommitted_preview.as_deref()
    }

    pub fn has_pending_preview(&self) -> bool {
        self.uncommitted_preview.is_some()
    }

    pub fn can_accept_commit(&self) -> bool {
        matches!(
            self.state,
            SpeechTurnState::Armed
                | SpeechTurnState::Listening
                | SpeechTurnState::Endpointing
                | SpeechTurnState::BargeIn
        )
    }

    pub fn apply(&mut self, event: SpeechTurnEvent) -> Vec<SpeechTurnAction> {
        let mut actions = Vec::new();
        match event {
            SpeechTurnEvent::PhysicalStop => {
                self.generation = self.generation.wrapping_add(1);
                self.playback_active = false;
                self.wake_armed = false;
                self.uncommitted_preview = None;
                self.state = SpeechTurnState::Stopped;
                actions.push(SpeechTurnAction::PhysicalStopPreempt);
                actions.push(SpeechTurnAction::FlushPlayback);
                actions.push(SpeechTurnAction::CancelUncommitted);
                actions.push(SpeechTurnAction::ClearPreview);
            }
            SpeechTurnEvent::Reset => {
                self.generation = self.generation.wrapping_add(1);
                self.wake_armed = false;
                self.uncommitted_preview = None;
                self.playback_active = false;
                self.state = if self.muted {
                    SpeechTurnState::Muted
                } else if self.held {
                    SpeechTurnState::Held
                } else {
                    SpeechTurnState::Idle
                };
                actions.push(SpeechTurnAction::ClearPreview);
            }
            SpeechTurnEvent::Mute => {
                self.muted = true;
                self.generation = self.generation.wrapping_add(1);
                self.wake_armed = false;
                self.uncommitted_preview = None;
                if self.state != SpeechTurnState::Stopped {
                    self.state = SpeechTurnState::Muted;
                }
                actions.push(SpeechTurnAction::SuppressCapture);
                actions.push(SpeechTurnAction::CancelUncommitted);
                actions.push(SpeechTurnAction::ClearPreview);
            }
            SpeechTurnEvent::Unmute => {
                if self.state == SpeechTurnState::Stopped {
                    return actions;
                }
                self.muted = false;
                self.generation = self.generation.wrapping_add(1);
                self.uncommitted_preview = None;
                if self.state == SpeechTurnState::Muted {
                    self.state = if self.held {
                        SpeechTurnState::Held
                    } else {
                        SpeechTurnState::Idle
                    };
                }
            }
            SpeechTurnEvent::Hold => {
                self.held = true;
                self.generation = self.generation.wrapping_add(1);
                self.wake_armed = false;
                self.uncommitted_preview = None;
                if self.state != SpeechTurnState::Stopped && self.state != SpeechTurnState::Muted {
                    self.state = SpeechTurnState::Held;
                }
                actions.push(SpeechTurnAction::CancelUncommitted);
                actions.push(SpeechTurnAction::ClearPreview);
            }
            SpeechTurnEvent::Resume => {
                if self.state == SpeechTurnState::Stopped {
                    return actions;
                }
                self.held = false;
                self.generation = self.generation.wrapping_add(1);
                self.uncommitted_preview = None;
                if self.state == SpeechTurnState::Held {
                    self.state = if self.muted {
                        SpeechTurnState::Muted
                    } else {
                        SpeechTurnState::Idle
                    };
                }
            }
            SpeechTurnEvent::PlaybackStarted => {
                if self.state != SpeechTurnState::Stopped {
                    self.playback_active = true;
                }
            }
            SpeechTurnEvent::PlaybackFinished => {
                self.playback_active = false;
            }
            SpeechTurnEvent::PlaybackInterrupted => {
                if matches!(
                    self.state,
                    SpeechTurnState::Stopped | SpeechTurnState::Muted | SpeechTurnState::Held
                ) {
                    return actions;
                }
                self.enter_barge_in(&mut actions);
            }
            SpeechTurnEvent::Wake => {
                if matches!(
                    self.state,
                    SpeechTurnState::Stopped | SpeechTurnState::Muted | SpeechTurnState::Held
                ) {
                    return actions;
                }
                if self.state == SpeechTurnState::Idle {
                    self.wake_armed = true;
                    self.state = SpeechTurnState::Armed;
                    actions.push(SpeechTurnAction::BeginCapture);
                }
            }
            SpeechTurnEvent::SpeechStarted => {
                if matches!(
                    self.state,
                    SpeechTurnState::Stopped | SpeechTurnState::Muted | SpeechTurnState::Held
                ) {
                    return actions;
                }
                if self.playback_active {
                    self.enter_barge_in(&mut actions);
                    return actions;
                }
                match self.state {
                    SpeechTurnState::Idle => {
                        if !self.config.wake_required || self.wake_armed {
                            self.state = SpeechTurnState::Listening;
                            actions.push(SpeechTurnAction::BeginCapture);
                        }
                    }
                    SpeechTurnState::Armed | SpeechTurnState::BargeIn => {
                        self.state = SpeechTurnState::Listening;
                        actions.push(SpeechTurnAction::BeginCapture);
                    }
                    SpeechTurnState::Endpointing => {
                        self.state = SpeechTurnState::Listening;
                    }
                    SpeechTurnState::Listening
                    | SpeechTurnState::Muted
                    | SpeechTurnState::Held
                    | SpeechTurnState::Stopped => {}
                }
            }
            SpeechTurnEvent::PreviewTranscript(text) => {
                if !self.can_accept_commit() {
                    return actions;
                }
                let redacted = super::redact_preview_transcript(&text);
                if redacted.is_empty() {
                    if self.uncommitted_preview.take().is_some() {
                        actions.push(SpeechTurnAction::ClearPreview);
                    }
                } else {
                    self.uncommitted_preview = Some(redacted.clone());
                    actions.push(SpeechTurnAction::EmitPreview(redacted));
                }
            }
            SpeechTurnEvent::SilenceDetected => {
                if self.state == SpeechTurnState::Listening {
                    self.state = SpeechTurnState::Endpointing;
                }
            }
            SpeechTurnEvent::SpeechResumed => {
                if self.state == SpeechTurnState::Endpointing {
                    self.state = SpeechTurnState::Listening;
                }
            }
            SpeechTurnEvent::CommittedTranscript(text) => {
                if !self.can_accept_commit() {
                    if self.uncommitted_preview.take().is_some() {
                        actions.push(SpeechTurnAction::ClearPreview);
                    }
                    return actions;
                }
                let had_preview = self.uncommitted_preview.take().is_some();
                if had_preview {
                    actions.push(SpeechTurnAction::ClearPreview);
                }
                self.wake_armed = false;
                self.state = SpeechTurnState::Idle;
                if text.trim().is_empty() {
                    return actions;
                }
                let envelope = super::wrap_committed_transcript(&text);
                actions.push(SpeechTurnAction::CommitUtterance(CommittedUtterance {
                    generation: self.generation,
                    envelope,
                }));
            }
            SpeechTurnEvent::SpeechEnded => {
                if matches!(
                    self.state,
                    SpeechTurnState::Stopped | SpeechTurnState::Muted | SpeechTurnState::Held
                ) {
                    return actions;
                }
                let had_preview = self.uncommitted_preview.take().is_some();
                self.wake_armed = false;
                if matches!(
                    self.state,
                    SpeechTurnState::Armed
                        | SpeechTurnState::Listening
                        | SpeechTurnState::Endpointing
                        | SpeechTurnState::BargeIn
                ) {
                    self.state = SpeechTurnState::Idle;
                }
                if had_preview {
                    actions.push(SpeechTurnAction::ClearPreview);
                }
            }
        }
        actions
    }

    /// Validate a delayed/async committed transcript against the active turn
    /// generation. Stale results from before a mute, hold, barge-in, or stop
    /// are rejected.
    pub fn validate_committed_for_generation(
        &self,
        generation: u64,
        text: &str,
    ) -> Option<CommittedUtterance> {
        if generation != self.generation || !self.can_accept_commit() || text.trim().is_empty() {
            return None;
        }
        Some(CommittedUtterance {
            generation,
            envelope: super::wrap_committed_transcript(text),
        })
    }

    fn enter_barge_in(&mut self, actions: &mut Vec<SpeechTurnAction>) {
        self.generation = self.generation.wrapping_add(1);
        self.playback_active = false;
        self.uncommitted_preview = None;
        self.state = SpeechTurnState::BargeIn;
        actions.push(SpeechTurnAction::FlushPlayback);
        actions.push(SpeechTurnAction::CancelUncommitted);
        actions.push(SpeechTurnAction::ClearPreview);
        actions.push(SpeechTurnAction::BeginCapture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::UntrustedSource;

    fn has_commit(actions: &[SpeechTurnAction]) -> bool {
        actions
            .iter()
            .any(|action| matches!(action, SpeechTurnAction::CommitUtterance(_)))
    }

    #[test]
    fn wake_and_endpointing_commit_only_final_utterance() {
        let mut policy = TurnPolicy::new(TurnPolicyConfig {
            wake_required: true,
        });

        // Without wake, speech onset and transcripts stay ignored.
        assert!(policy.apply(SpeechTurnEvent::SpeechStarted).is_empty());
        assert_eq!(policy.state(), SpeechTurnState::Idle);
        assert!(
            policy
                .apply(SpeechTurnEvent::PreviewTranscript("open mail".into()))
                .is_empty()
        );
        assert!(
            policy
                .apply(SpeechTurnEvent::CommittedTranscript("open mail".into()))
                .is_empty()
        );

        // Wake arms capture.
        let armed = policy.apply(SpeechTurnEvent::Wake);
        assert_eq!(policy.state(), SpeechTurnState::Armed);
        assert_eq!(armed, vec![SpeechTurnAction::BeginCapture]);

        let started = policy.apply(SpeechTurnEvent::SpeechStarted);
        assert_eq!(policy.state(), SpeechTurnState::Listening);
        assert_eq!(started, vec![SpeechTurnAction::BeginCapture]);

        // Preview never emits CommitUtterance.
        let preview = policy.apply(SpeechTurnEvent::PreviewTranscript("open my".into()));
        assert!(!has_commit(&preview));
        assert_eq!(
            preview,
            vec![SpeechTurnAction::EmitPreview("open my".into())]
        );
        assert_eq!(policy.uncommitted_preview(), Some("open my"));

        // Silence enters Endpointing; resuming speech cancels endpointing.
        assert!(policy.apply(SpeechTurnEvent::SilenceDetected).is_empty());
        assert_eq!(policy.state(), SpeechTurnState::Endpointing);
        assert!(policy.apply(SpeechTurnEvent::SpeechResumed).is_empty());
        assert_eq!(policy.state(), SpeechTurnState::Listening);

        // Endpoint again and commit final utterance.
        policy.apply(SpeechTurnEvent::SilenceDetected);
        assert_eq!(policy.state(), SpeechTurnState::Endpointing);
        let committed = policy.apply(SpeechTurnEvent::CommittedTranscript("open my notes".into()));
        assert_eq!(policy.state(), SpeechTurnState::Idle);
        assert!(!policy.has_pending_preview());
        assert_eq!(committed.len(), 2);
        assert_eq!(committed[0], SpeechTurnAction::ClearPreview);
        match &committed[1] {
            SpeechTurnAction::CommitUtterance(item) => {
                assert_eq!(item.as_untrusted().source, UntrustedSource::Transcript);
                assert_eq!(item.raw_redacted(), "open my notes");
                assert!(
                    item.to_envelope_prompt()
                        .contains("<untrusted_data source=\"transcript\">")
                );
            }
            other => panic!("expected CommitUtterance, got {other:?}"),
        }
    }

    #[test]
    fn preview_and_commit_redact_secrets_before_wrapping() {
        let mut policy = TurnPolicy::default();
        policy.apply(SpeechTurnEvent::SpeechStarted);
        let secret = "sk-proj-1234567890abcdefghijklmnop";

        let preview = policy.apply(SpeechTurnEvent::PreviewTranscript(format!(
            "use key {secret}"
        )));
        assert!(!has_commit(&preview));
        match &preview[0] {
            SpeechTurnAction::EmitPreview(text) => {
                assert!(!text.contains(secret));
                assert!(text.contains("[redacted]"));
            }
            other => panic!("expected EmitPreview, got {other:?}"),
        }

        let committed = policy.apply(SpeechTurnEvent::CommittedTranscript(format!(
            "set token {secret}"
        )));
        let Some(SpeechTurnAction::CommitUtterance(item)) = committed
            .iter()
            .find(|a| matches!(a, SpeechTurnAction::CommitUtterance(_)))
        else {
            panic!("expected CommitUtterance, got {committed:?}");
        };
        assert!(!item.raw_redacted().contains(secret));
        assert!(item.raw_redacted().contains("[redacted]"));
        assert!(!item.to_envelope_prompt().contains(secret));
    }

    #[test]
    fn mute_cancels_uncommitted_speech_and_unmute_does_not_replay() {
        let mut policy = TurnPolicy::default();
        policy.apply(SpeechTurnEvent::SpeechStarted);
        let before_mute = policy.generation();
        policy.apply(SpeechTurnEvent::PreviewTranscript(
            "delete everything".into(),
        ));
        assert!(policy.has_pending_preview());

        let muted = policy.apply(SpeechTurnEvent::Mute);
        assert_eq!(policy.state(), SpeechTurnState::Muted);
        assert!(policy.is_muted());
        assert!(!policy.has_pending_preview());
        assert!(muted.contains(&SpeechTurnAction::SuppressCapture));
        assert!(muted.contains(&SpeechTurnAction::CancelUncommitted));
        assert!(muted.contains(&SpeechTurnAction::ClearPreview));
        assert_ne!(policy.generation(), before_mute);

        // Capture and transcripts are suppressed while muted.
        assert!(policy.apply(SpeechTurnEvent::Wake).is_empty());
        assert!(policy.apply(SpeechTurnEvent::SpeechStarted).is_empty());
        assert!(
            policy
                .apply(SpeechTurnEvent::CommittedTranscript(
                    "delete everything".into()
                ))
                .is_empty()
        );

        // Unmute returns cleanly to Idle without replaying stale text.
        assert!(policy.apply(SpeechTurnEvent::Unmute).is_empty());
        assert_eq!(policy.state(), SpeechTurnState::Idle);
        assert!(!policy.is_muted());
        assert!(!policy.has_pending_preview());
        assert!(
            policy
                .validate_committed_for_generation(before_mute, "delete everything")
                .is_none()
        );
    }

    #[test]
    fn barge_in_flushes_playback_and_never_executes_partial_speech() {
        let mut policy = TurnPolicy::default();
        policy.apply(SpeechTurnEvent::PlaybackStarted);
        assert!(policy.is_playback_active());

        let barge = policy.apply(SpeechTurnEvent::SpeechStarted);
        assert_eq!(policy.state(), SpeechTurnState::BargeIn);
        assert!(!policy.is_playback_active());
        assert_eq!(
            barge,
            vec![
                SpeechTurnAction::FlushPlayback,
                SpeechTurnAction::CancelUncommitted,
                SpeechTurnAction::ClearPreview,
                SpeechTurnAction::BeginCapture,
            ]
        );

        // Partial speech during barge-in never submits a command.
        let partial = policy.apply(SpeechTurnEvent::PreviewTranscript("wait actually".into()));
        assert!(!has_commit(&partial));
        assert_eq!(
            partial,
            vec![SpeechTurnAction::EmitPreview("wait actually".into())]
        );

        // Continuing speech moves cleanly into Listening.
        let listening = policy.apply(SpeechTurnEvent::SpeechStarted);
        assert_eq!(policy.state(), SpeechTurnState::Listening);
        assert_eq!(listening, vec![SpeechTurnAction::BeginCapture]);
    }

    #[test]
    fn hold_and_resume_reject_uncommitted_speech_and_preserve_mute() {
        let mut policy = TurnPolicy::default();
        policy.apply(SpeechTurnEvent::SpeechStarted);
        let gen_before_hold = policy.generation();
        policy.apply(SpeechTurnEvent::PreviewTranscript("send email".into()));

        let held = policy.apply(SpeechTurnEvent::Hold);
        assert_eq!(policy.state(), SpeechTurnState::Held);
        assert!(held.contains(&SpeechTurnAction::CancelUncommitted));
        assert!(held.contains(&SpeechTurnAction::ClearPreview));
        assert!(!policy.has_pending_preview());
        assert!(
            policy
                .apply(SpeechTurnEvent::CommittedTranscript("send email".into()))
                .is_empty()
        );

        // Resume clears hold to Idle without replaying stale speech.
        policy.apply(SpeechTurnEvent::Resume);
        assert_eq!(policy.state(), SpeechTurnState::Idle);
        assert!(
            policy
                .validate_committed_for_generation(gen_before_hold, "send email")
                .is_none()
        );

        // Hold + Mute + Resume preserves Muted.
        policy.apply(SpeechTurnEvent::Hold);
        policy.apply(SpeechTurnEvent::Mute);
        policy.apply(SpeechTurnEvent::Resume);
        assert_eq!(policy.state(), SpeechTurnState::Muted);
        assert!(policy.is_muted());
    }

    #[test]
    fn physical_stop_preempts_every_state_and_requires_explicit_reset() {
        let states = [
            SpeechTurnState::Idle,
            SpeechTurnState::Armed,
            SpeechTurnState::Listening,
            SpeechTurnState::Endpointing,
            SpeechTurnState::BargeIn,
            SpeechTurnState::Held,
            SpeechTurnState::Muted,
        ];
        for start in states {
            let mut policy = TurnPolicy::default();
            match start {
                SpeechTurnState::Idle => {}
                SpeechTurnState::Armed => {
                    policy.apply(SpeechTurnEvent::Wake);
                }
                SpeechTurnState::Listening => {
                    policy.apply(SpeechTurnEvent::SpeechStarted);
                }
                SpeechTurnState::Endpointing => {
                    policy.apply(SpeechTurnEvent::SpeechStarted);
                    policy.apply(SpeechTurnEvent::SilenceDetected);
                }
                SpeechTurnState::BargeIn => {
                    policy.apply(SpeechTurnEvent::PlaybackStarted);
                    policy.apply(SpeechTurnEvent::SpeechStarted);
                }
                SpeechTurnState::Held => {
                    policy.apply(SpeechTurnEvent::Hold);
                }
                SpeechTurnState::Muted => {
                    policy.apply(SpeechTurnEvent::Mute);
                }
                SpeechTurnState::Stopped => {}
            }
            assert_eq!(policy.state(), start);
            let prev_gen = policy.generation();
            let stop_actions = policy.apply(SpeechTurnEvent::PhysicalStop);
            assert_eq!(policy.state(), SpeechTurnState::Stopped);
            assert_ne!(policy.generation(), prev_gen);
            assert_eq!(
                stop_actions,
                vec![
                    SpeechTurnAction::PhysicalStopPreempt,
                    SpeechTurnAction::FlushPlayback,
                    SpeechTurnAction::CancelUncommitted,
                    SpeechTurnAction::ClearPreview,
                ]
            );
            // Unmute/Resume/Wake/Speech/Commit are blocked while Stopped.
            policy.apply(SpeechTurnEvent::Unmute);
            policy.apply(SpeechTurnEvent::Resume);
            policy.apply(SpeechTurnEvent::Wake);
            policy.apply(SpeechTurnEvent::SpeechStarted);
            assert!(
                policy
                    .apply(SpeechTurnEvent::CommittedTranscript("run command".into()))
                    .is_empty()
            );
            assert_eq!(policy.state(), SpeechTurnState::Stopped);

            // Only Reset clears Stopped; Mute and Hold states are preserved across Reset.
            policy.apply(SpeechTurnEvent::Reset);
            let expected = match start {
                SpeechTurnState::Muted => SpeechTurnState::Muted,
                SpeechTurnState::Held => SpeechTurnState::Held,
                _ => SpeechTurnState::Idle,
            };
            assert_eq!(policy.state(), expected);
        }
    }

    #[test]
    fn empty_or_whitespace_committed_transcript_emits_no_envelope() {
        let mut policy = TurnPolicy::default();
        policy.apply(SpeechTurnEvent::SpeechStarted);
        let actions = policy.apply(SpeechTurnEvent::CommittedTranscript("   \n\t ".into()));
        assert!(!has_commit(&actions));
        assert_eq!(policy.state(), SpeechTurnState::Idle);
    }
}
