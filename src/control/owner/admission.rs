use super::{Action, ControlError, Duration, Reason, Target, Update, Work, gate};
use crate::control::ExecutionMode;
use crate::desktop::{TextEntryEvidence, WindowIdentity};
use crate::models::{
    ModelError, RiskEscalation, RiskInput,
    motor::{is_explicit, is_explicit_query},
};

/// Points and pixel bounds refer to the frame the model saw. Descriptive
/// queries can be resolved against a fresh capture on the first turn.
pub(super) fn uses_frame_coordinates(update: &Update) -> bool {
    match update {
        Update::SceneDelta { changes, .. } => !changes.is_empty(),
        Update::SemanticAction { intent, target, .. }
            if intent.eq_ignore_ascii_case("click") || gate::destructive(intent) =>
        {
            let query = if target.trim().is_empty() {
                intent
            } else {
                target
            };
            is_explicit_query(query)
        }
        Update::Ready(action) => match action {
            Action::Click { target, .. }
            | Action::Move { target }
            | Action::Scroll { target, .. }
            | Action::Inspect {
                target: Some(target),
            } => is_explicit(target),
            Action::Drag { from, to } => is_explicit(from) || is_explicit(to),
            Action::Circle { .. }
            | Action::Box { .. }
            | Action::Arrow { .. }
            | Action::Label { .. } => true,
            Action::Inspect { target: None }
            | Action::Clear
            | Action::Stop
            | Action::Wait(_)
            | Action::Key { .. }
            | Action::Text(_) => false,
        },
        Update::Block(block) => block
            .steps()
            .iter()
            .any(|step| uses_frame_coordinates(&Update::Ready(step.clone().into()))),
        _ => false,
    }
}

/// Final disposition of one step, including the repeat guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmissionDecision {
    Allow,
    Plan(crate::control::ResolvedAction),
    Review {
        review_id: u64,
        ask_action: crate::control::AskAction,
    },
    Block(Reason),
    RepeatBlocked,
}

pub(super) struct SafetyAdmission {
    pub review_id: u64,
    pub repeated: bool,
    pub visual_context: bool,
}

// A risk check needs fresh evidence without replacing a caller's observation.
async fn risk_capture(work: &mut Work) -> Result<super::Observation, ControlError> {
    let request = work.capture_request.clone();
    if work.last.is_some() {
        work.capture_raw(request, None).await
    } else {
        work.capture(request).await
    }
}

impl SafetyAdmission {
    pub async fn decide(
        &self,
        update: &Update,
        work: &mut Work,
    ) -> Result<AdmissionDecision, ControlError> {
        let nodes = update.node_ids().next().is_some();
        let own_target = Self::targets_own_window(update, work);
        let log_decision = |work: &Work,
                            risk: Option<crate::control::RiskCategory>,
                            outcome: crate::telemetry::ActionOutcome,
                            sensitive: bool,
                            reason: Option<&str>| {
            if let Some(sink) = &work.telemetry_sink {
                let (action_kind, target_summary, redacted) =
                    crate::telemetry::action_log::summarize_update(update, sensitive);
                let _ = sink.record(crate::telemetry::TelemetryEvent::Action(
                    crate::telemetry::ActionLogRecord {
                        timestamp_ms: crate::telemetry::action_log::now_unix_ms(),
                        session_id: work.session_id.clone(),
                        source: work.action_source,
                        permission_mode: work.permission_mode,
                        action_kind,
                        target_summary,
                        risk_category: risk,
                        outcome,
                        sensitive_redacted: redacted,
                        reason: reason.map(crate::telemetry::action_log::redact_secrets),
                    },
                ));
            }
        };
        // Check Aries hard blocks unconditionally (both Ask and Full modes),
        // including rolling line detection across split typing/key/paste actions.
        let hard_block = match crate::control::permission::evaluate_permission_gate(
            work.permission_mode,
            update,
            work.entry.as_ref(),
            own_target,
        ) {
            crate::control::GateDecision::HardBlock(reason) => Some(reason),
            _ => work.typed_input.lock().unwrap().check(update),
        };
        if let Some(reason) = hard_block {
            if let Some(attempt) = &work.attempt {
                attempt.refuse(super::RefusalCode::PolicyDenied);
            }
            let sensitive =
                crate::control::permission::classify_update_risk(update, work.entry.as_ref())
                    == Some(crate::control::RiskCategory::Credentials);
            log_decision(
                work,
                None,
                crate::telemetry::ActionOutcome::Blocked,
                sensitive,
                Some(reason.message()),
            );
            return Ok(AdmissionDecision::Block(reason.message().into()));
        }
        let mut base = self.safety(update, work, nodes).await?;
        let ask_action = match &base {
            AdmissionDecision::Review { ask_action, .. } => Some(*ask_action),
            _ => None,
        };
        let risk_cat =
            crate::control::permission::classify_update_risk(update, work.entry.as_ref())
                .or_else(|| ask_action.and_then(crate::control::AskAction::risk_category));
        let sensitive = matches!(work.entry, Some(TextEntryEvidence::Protected))
            || risk_cat == Some(crate::control::RiskCategory::Credentials);
        match &base {
            AdmissionDecision::Allow => {
                // `Work::apply_edge` records the resolved `Primitive::Text` /
                // `Primitive::Key` stream exactly once for both `Action::Text`
                // and `clipboard_paste`. Recording `clipboard_paste` here too
                // doubled each chunk (turning `"ENABLE " + "FU" + "LL"` into
                // `"ENABLE ENABLE FUFULL"` and bypassing `TypedInputGuard`).
                log_decision(
                    work,
                    risk_cat,
                    crate::telemetry::ActionOutcome::Allowed,
                    sensitive,
                    None,
                )
            }
            AdmissionDecision::Review { .. } => log_decision(
                work,
                risk_cat,
                crate::telemetry::ActionOutcome::WaitingConfirmation,
                sensitive,
                risk_cat.map(|c| c.label()),
            ),
            AdmissionDecision::Block(reason) => log_decision(
                work,
                risk_cat,
                crate::telemetry::ActionOutcome::Blocked,
                sensitive,
                Some(reason),
            ),
            AdmissionDecision::RepeatBlocked => log_decision(
                work,
                risk_cat,
                crate::telemetry::ActionOutcome::Blocked,
                sensitive,
                Some("repeat_blocked"),
            ),
            AdmissionDecision::Plan(_) => {}
        }
        let review = matches!(base, AdmissionDecision::Review { .. });
        if !matches!(
            base,
            AdmissionDecision::Allow | AdmissionDecision::Review { .. }
        ) || (review && !work.overlay.supports_confirmation() && work.entry.is_none())
        {
            return Ok(base);
        }
        let Some(attempt) = work.attempt.clone() else {
            return Ok(base);
        };
        // Unrestricted native trajectories resolve at their actual motor edge.
        // A configured policy must see the resolved proposal before review.
        if !nodes
            && work.policy.gate.settings == Default::default()
            && work.entry.is_none()
            && attempt.hold.is_none()
            && attempt.effect == super::Effect::DesktopInput
            && (review
                || matches!(update, Update::Ready(_))
                || matches!(update,Update::SemanticAction{intent,..} if intent.eq_ignore_ascii_case("focus_window")))
        {
            return Ok(base);
        }
        let frame = work.before().await?;
        let pin = work.resolve(update, &frame, frame.bounds).await?;
        if matches!(base, AdmissionDecision::Allow)
            && matches!(
                &pin.step,
                super::ResolvedStep::LaunchApp(id) if gate::shell(id) || gate::destructive(id)
            )
        {
            base = AdmissionDecision::Review {
                review_id: self.review_id,
                ask_action: crate::control::permission::classify_update_risk(
                    update,
                    work.entry.as_ref(),
                )
                .map(crate::control::RiskCategory::ask_action)
                .map(review_ask_action)
                .unwrap_or_else(default_review_ask_action),
            };
        }
        let decision = match work.evaluate(&frame, &pin).await {
            Ok(decision) => decision,
            Err(err) => {
                if let Some(code) = attempt.progress.lock().unwrap().refusal {
                    return Ok(AdmissionDecision::Block(code.label().into()));
                }
                return Err(err);
            }
        };
        let _ = attempt.resolved.set(pin);
        // Full mode never prompts or blocks on legacy ProtectedEntry/Review rules
        // (Aries hard blocks already ran above and at dispatch).
        if work.permission_mode.is_full() && work.ctx.execution_mode == ExecutionMode::Standard {
            return Ok(AdmissionDecision::Allow);
        }
        match decision.restrict(
            base,
            work.overlay
                .supports_confirmation()
                .then_some(self.review_id),
        ) {
            Ok(admission) => Ok(admission),
            Err(code) => {
                attempt.refuse(code);
                Ok(AdmissionDecision::Block(code.label().into()))
            }
        }
    }

    fn targets_own_window(update: &Update, work: &Work) -> bool {
        if let Update::SemanticAction { intent, target, .. } = update
            && is_own_window_semantic_target(intent)
            && work.desktop.is_own_window_id(target)
        {
            return true;
        }
        if let Some(frame) = work.last.as_ref() {
            if let Update::Ready(action) = update {
                let point = match action {
                    Action::Click {
                        target: Target::Point(p),
                        ..
                    }
                    | Action::Move {
                        target: Target::Point(p),
                    }
                    | Action::Scroll {
                        target: Target::Point(p),
                        ..
                    } => Some(*p),
                    Action::Drag { from, to } => {
                        let own = |t: &Target| match t {
                            Target::Point(p) => p
                                .to_pixel(frame.bounds)
                                .ok()
                                .is_some_and(|(x, y)| work.desktop.is_own_point(x, y)),
                            _ => false,
                        };
                        if own(from) || own(to) {
                            return true;
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(p) = point
                    && let Ok((x, y)) = p.to_pixel(frame.bounds)
                    && work.desktop.is_own_point(x, y)
                {
                    return true;
                }
            }
            let touches_active =
                matches!(update, Update::Ready(Action::Text(_) | Action::Key { .. }))
                    || matches!(
                        update,
                        Update::SemanticAction { intent, target, .. }
                            if is_own_window_active_semantic(intent, target)
                    );
            if touches_active
                && crate::control::permission::is_own_window_info(frame.active_window.as_ref())
            {
                return true;
            }
        }
        false
    }

    async fn safety(
        &self,
        update: &Update,
        work: &mut Work,
        nodes: bool,
    ) -> Result<AdmissionDecision, ControlError> {
        if matches!(update, Update::StillExport) {
            return Ok(if work.ctx.execution_mode == ExecutionMode::StepConfirm {
                AdmissionDecision::Review {
                    review_id: self.review_id,
                    ask_action: default_review_ask_action(),
                }
            } else {
                AdmissionDecision::Allow
            });
        }
        super::ControlValidation::update(update)?;
        let mode = work.ctx.execution_mode;
        if mode == ExecutionMode::Guide {
            return Ok(AdmissionDecision::Block(
                "Desktop input is disabled in Guide mode".into(),
            ));
        }
        let is_plain_enter = gate::is_plain_enter_update(update);
        let enter_window = if is_plain_enter {
            if mode == ExecutionMode::StepConfirm {
                // StepConfirm reviews every action and recaptures the pin itself,
                // so reuse any caller observation instead of consuming a capture.
                work.last
                    .as_ref()
                    .and_then(|frame| frame.active_window.as_ref())
                    .map(WindowIdentity::from)
            } else {
                risk_capture(work)
                    .await?
                    .active_window
                    .as_ref()
                    .map(WindowIdentity::from)
            }
        } else {
            None
        };
        let ask_action = match crate::control::permission::evaluate_ask_action(
            work.permission_mode,
            update,
            work.entry.as_ref(),
            enter_window.as_ref(),
            None,
            Self::targets_own_window(update, work),
        ) {
            Ok(action) => action,
            Err(reason) => return Ok(AdmissionDecision::Block(reason.message().into())),
        };
        let allow_search_enter = is_plain_enter
            && ask_action == crate::control::AskAction::Allow
            && gate::is_search_or_address_bar(enter_window.as_ref(), None);
        let mut node_review = false;
        if nodes {
            let checked = if work.semantic.is_some() {
                let frame = work.capture(work.capture_request.clone()).await?;
                work.check_nodes(update, &frame).await
            } else {
                Err(super::RefusalCode::StaleContext)
            };
            match checked {
                Ok(review) => node_review = review,
                Err(code) => {
                    if let Some(attempt) = &work.attempt {
                        attempt.refuse(code);
                    }
                    return Ok(AdmissionDecision::Block(code.label().into()));
                }
            }
        }
        if mode == ExecutionMode::DryRun {
            let frame = work.before().await?;
            let action = match update {
                Update::Ready(Action::Wait(delay)) => super::ResolvedAction::wait(&frame, *delay),
                _ => work.resolve(update, &frame, frame.bounds).await?,
            };
            return Ok(AdmissionDecision::Plan(action));
        }
        if self.repeated {
            return Ok(AdmissionDecision::RepeatBlocked);
        }
        if gate::protected_entry(update) {
            work.entry = Some(work.wait(work.desktop.text_entry_evidence()).await?);
        }
        // Full mode never prompts for any risky category (hard blocks already ran in decide).
        if work.permission_mode.is_full() && mode == ExecutionMode::Standard {
            work.decider_calls_saved += 1;
            return Ok(AdmissionDecision::Allow);
        }
        let aries_risk =
            crate::control::permission::classify_update_risk(update, work.entry.as_ref());
        // Always check a fresh capture when considering the plain-text-editor
        // newline exemption so a stale previous window can never pass for Notepad.
        let plain_editor_text = matches!(update, Update::Ready(Action::Text(_)))
            && aries_risk.is_none()
            && !matches!(
                work.entry,
                Some(TextEntryEvidence::UnknownFocus { .. } | TextEntryEvidence::Protected)
            )
            && match risk_capture(work).await {
                Ok(obs) => gate::is_plain_text_editor(obs.active_window.as_ref()),
                Err(_) => false,
            };
        let entry = &work.entry;
        let floor = if node_review
            || mode == ExecutionMode::StepConfirm
            || aries_risk.is_some()
            || ask_action != crate::control::AskAction::Allow
            || matches!(
                entry,
                Some(TextEntryEvidence::UnknownFocus { .. } | TextEntryEvidence::Protected)
            )
            || (matches!(entry, Some(TextEntryEvidence::Unavailable))
                && work.policy.requires_clear())
        {
            true
        } else if gate::single_backspace(update) {
            !gate::editable(&work.capture(work.capture_request.clone()).await?)
        } else if plain_editor_text {
            gate::requires_review_in_plain_editor(update)
        } else if allow_search_enter {
            false
        } else {
            gate::requires_review(update)
        };
        // Plain multi-line prose inside a verified text editor (no risky category,
        // no shell payload, no protected/unknown focus) does not need confirmation.
        if plain_editor_text && !floor {
            work.decider_calls_saved += 1;
            return Ok(AdmissionDecision::Allow);
        }
        // Pointer moves, scrolls, and harmless navigation shortcuts press nothing
        // destructive, so once the mandatory floor has passed they run without
        // blocking on a decider model call.
        if !floor
            && (matches!(
                update,
                Update::Ready(Action::Move { .. } | Action::Scroll { .. })
            ) || is_safe_navigation_chord(update))
        {
            work.decider_calls_saved += 1;
            return Ok(AdmissionDecision::Allow);
        }
        // When the unified permission gate already allows an unflagged action
        // in Standard mode (no mandatory floor, no visual-context override),
        // skip the redundant decider model call.
        let gate_allows = matches!(
            crate::control::permission::evaluate_permission_gate(
                work.permission_mode,
                update,
                work.entry.as_ref(),
                Self::targets_own_window(update, work),
            ),
            crate::control::GateDecision::Allow
        );
        if !floor && gate_allows && mode == ExecutionMode::Standard && !self.visual_context {
            work.decider_calls_saved += 1;
            return Ok(AdmissionDecision::Allow);
        }
        // A decider never receives an opportunity to waive the mandatory floor.
        if !floor {
            let (editable, frame) = match update {
                Update::Ready(Action::Text(_)) if mode == ExecutionMode::Standard => {
                    // Focus evidence is optional: unavailable capture stays None (fail-closed)
                    // instead of aborting before execution or post-action verification.
                    let editable = match risk_capture(work).await {
                        Ok(obs) => Some(gate::editable(&obs)),
                        Err(ControlError::Desktop(_)) => None,
                        Err(error) => return Err(error),
                    };
                    (editable, None)
                }
                Update::Ready(Action::Click {
                    target: Target::Node(_),
                    ..
                }) => (None, Some(work.before().await?.frame)),
                Update::Ready(Action::Click {
                    target: Target::Point(_),
                    ..
                }) if self.visual_context => (None, Some(risk_capture(work).await?.frame)),
                _ => (None, None),
            };
            let input = RiskInput {
                update: update.clone(),
                frame,
            };
            match work
                .decide(|decider, ctx| decider.risk_escalation_with_focus(ctx, input, editable))
                .await
            {
                // Only reached when the mandatory floor passed, so Allow clears an
                // unflagged action. It can never waive a floor rule.
                Ok(RiskEscalation::Allow) => return Ok(AdmissionDecision::Allow),
                Ok(RiskEscalation::Review) | Err(ModelError::DeadlineExceeded) => {}
                Err(ModelError::Transport(_) | ModelError::Http { .. } | ModelError::Io { .. }) => {
                    tracing::warn!("risk_advice_unavailable");
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            work.decider_calls_saved += 1;
        }

        Ok(AdmissionDecision::Review {
            review_id: self.review_id,
            ask_action: review_ask_action(ask_action),
        })
    }
}

fn is_own_window_semantic_target(intent: &str) -> bool {
    intent.eq_ignore_ascii_case("minimize_window")
        || intent.eq_ignore_ascii_case("close_window")
        || intent.eq_ignore_ascii_case("focus_window")
}

fn default_review_ask_action() -> crate::control::AskAction {
    crate::control::AskAction::ConfirmYesNo(crate::control::RiskCategory::UnclassifiedAction)
}

fn review_ask_action(action: crate::control::AskAction) -> crate::control::AskAction {
    if action == crate::control::AskAction::Allow {
        default_review_ask_action()
    } else {
        action
    }
}

fn is_own_window_active_semantic(intent: &str, target: &str) -> bool {
    (intent.eq_ignore_ascii_case("minimize_window") || intent.eq_ignore_ascii_case("close_window"))
        && target.eq_ignore_ascii_case("active")
        || intent.eq_ignore_ascii_case("clipboard_paste")
}

/// True only for harmless, reversible navigation/focus chords that never send,
/// delete, close, submit, or execute commands.
pub(super) fn is_safe_navigation_chord(update: &Update) -> bool {
    let Update::Ready(Action::Key { chord }) = update else {
        return false;
    };
    let mut keys: Vec<String> = chord
        .iter()
        .map(|k| match k.trim().to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "lctrl" | "rctrl" => "ctrl".into(),
            "menu" | "alt" | "lalt" | "ralt" => "alt".into(),
            "arrowup" | "up" => "up".into(),
            "arrowdown" | "down" => "down".into(),
            "arrowleft" | "left" => "left".into(),
            "arrowright" | "right" => "right".into(),
            "pgup" | "pageup" => "pageup".into(),
            "pgdn" | "pagedown" => "pagedown".into(),
            other => other.into(),
        })
        .collect();
    keys.sort();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    matches!(
        refs.as_slice(),
        ["tab"]
            | ["shift", "tab"]
            | ["up"]
            | ["down"]
            | ["left"]
            | ["right"]
            | ["home"]
            | ["end"]
            | ["pageup"]
            | ["pagedown"]
            | ["a", "ctrl"]
            | ["c", "ctrl"]
            | ["ctrl", "f"]
            | ["ctrl", "l"]
            | ["ctrl", "t"]
            | ["ctrl", "tab"]
            | ["ctrl", "shift", "tab"]
            | ["alt", "tab"]
    )
}

impl super::ResolvedAction {
    pub(super) fn wait(frame: &super::Observation, delay: Duration) -> Self {
        Self {
            observation_id: frame.observation_id,
            bounds: frame.bounds,
            step: super::ResolvedStep::Wait(delay),
        }
    }
}

#[cfg(test)]
mod nav_tests {
    use super::*;

    fn key(chord: &[&str]) -> Update {
        Update::Ready(Action::Key {
            chord: chord.iter().map(|s| (*s).to_string()).collect(),
        })
    }

    #[test]
    fn allows_harmless_navigation_and_blocks_destructive_chords() {
        for safe in [
            &["Ctrl", "L"][..],
            &["ctrl", "t"][..],
            &["Tab"][..],
            &["Shift", "Tab"][..],
            &["Alt", "Tab"][..],
            &["ArrowDown"][..],
            &["Control", "c"][..],
        ] {
            assert!(
                is_safe_navigation_chord(&key(safe)),
                "expected safe: {safe:?}"
            );
        }
        for gated in [
            &["Ctrl", "W"][..],
            &["Alt", "F4"][..],
            &["Shift", "Delete"][..],
            &["Enter"][..],
            &["Ctrl", "V"][..],
        ] {
            assert!(
                !is_safe_navigation_chord(&key(gated)),
                "expected gated: {gated:?}"
            );
        }
    }

    #[test]
    fn own_window_semantic_matching_is_case_insensitive_and_covers_paste() {
        assert!(is_own_window_semantic_target("close_window"));
        assert!(is_own_window_semantic_target("CLOSE_WINDOW"));
        assert!(is_own_window_semantic_target("Focus_Window"));
        assert!(is_own_window_semantic_target("MINIMIZE_WINDOW"));
        assert!(!is_own_window_semantic_target("launch_app"));

        assert!(is_own_window_active_semantic("CLOSE_WINDOW", "ACTIVE"));
        assert!(is_own_window_active_semantic("minimize_window", "active"));
        assert!(is_own_window_active_semantic("CLIPBOARD_PASTE", ""));
        assert!(!is_own_window_active_semantic("close_window", "other-win"));
    }
}
