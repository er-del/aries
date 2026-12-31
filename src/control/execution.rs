//! One Owner-issued step survives admission, review, dispatch and verification.
use std::sync::{Mutex, OnceLock};

use super::{
    policy::{BoundDecision, PolicyAction, PolicyGate, PolicyRequest, PolicyState},
    work::Work,
    *,
};
use crate::desktop::{
    CheckResult, EntryEvidence, EntryReason, EntrySource, EntryState, InterventionSource,
    ObservationRef, SurfaceEvidence, TargetBinding, TextEntryEvidence, WindowGeometry,
    WindowIdentity,
};

pub(super) const EXTERNAL_EVIDENCE_MAX_AGE: Duration = Duration::from_millis(250);

pub(super) struct Policy {
    pub gate: PolicyGate,
    state: Mutex<PolicyState>,
    source: EntrySource,
    started: Instant,
}

impl Policy {
    pub fn new(config: &ControlConfig, desktop: &dyn DesktopBackend) -> Self {
        let source = match desktop.capabilities().intervention.map(|c| c.source) {
            Some(InterventionSource::QuartzEventTap) => EntrySource::Ax,
            Some(InterventionSource::Win32LowLevelHook) => EntrySource::Uia,
            _ if cfg!(target_os = "macos") => EntrySource::Ax,
            _ if cfg!(windows) => EntrySource::Uia,
            _ => EntrySource::AtSpi,
        };
        Self {
            gate: PolicyGate {
                settings: config.policy.clone(),
                revision: 1,
            },
            state: Mutex::new(PolicyState::for_desktop(config.unknown_text_focus, source)),
            source,
            started: Instant::now(),
        }
    }

    pub fn requires_clear(&self) -> bool {
        self.source == EntrySource::Ax || self.gate.settings.require_verified_non_protected_entry
    }

    fn entry(&self, value: &TextEntryEvidence, window: Option<WindowIdentity>) -> EntryEvidence {
        let (state, reason) = match value {
            TextEntryEvidence::Unavailable => {
                (EntryState::Unavailable, Some(EntryReason::Unsupported))
            }
            TextEntryEvidence::Protected => (EntryState::Protected, None),
            TextEntryEvidence::Clear => (EntryState::Clear, None),
            TextEntryEvidence::UnknownFocus { .. } => {
                (EntryState::UnknownFocus, Some(EntryReason::NoValue))
            }
        };
        EntryEvidence {
            window: TextEntryEvidence::sampled_window(window),
            sample: EntryEvidenceRef {
                source: self.source,
                state,
                reason,
                sampled_mono_us: self.started.elapsed().as_micros() as u64,
            },
        }
    }

    pub fn check_entry(
        &self,
        a: &Attempt,
        live: &TextEntryEvidence,
        original: &TextEntryEvidence,
    ) -> Result<(), ReviewRejection> {
        let Some(bound) = a.bound.get() else {
            return Err(ReviewRejection::EntryBlocked);
        };
        let mut request = bound.request().clone();
        request.entry = Some(self.entry(live, request.target.evidence.foreground.clone()));
        let result = self
            .gate
            .recheck(&mut self.state.lock().unwrap(), bound, &request);
        match result {
            Err(code @ (RefusalCode::ProtectedEntry | RefusalCode::EntryEvidenceRequired)) => {
                a.refuse(code);
                Err(ReviewRejection::EntryBlocked)
            }
            Ok(PolicyDecision::Deny(reason)) => {
                a.progress.lock().unwrap().decision = Some(PolicyDecision::Deny(reason));
                a.refuse(reason.refusal_code());
                Err(ReviewRejection::EntryBlocked)
            }
            _ if live != original => Err(ReviewRejection::FocusChanged),
            Ok(PolicyDecision::Pass | PolicyDecision::RequireReview { .. }) => Ok(()),
            Err(code) => {
                a.refuse(code);
                Err(ReviewRejection::EntryBlocked)
            }
        }
    }
}

pub(super) struct Progress {
    pub evidence: EvidenceRefs,
    pub dispatch: DispatchDisposition,
    pub decision: Option<PolicyDecision>,
    pub defer_proposal: bool,
    pub refusal: Option<RefusalCode>,
    pub received: Option<bool>,
    pub application: Option<crate::surface::ApplicationDisposition>,
    pub held: Option<HeldInputs>,
}

pub(super) struct Attempt {
    pub step: StepRef,
    pub effect: Effect,
    pub deadline: Instant,
    pub progress: Mutex<Progress>,
    pub bound: OnceLock<BoundDecision>,
    pub resolved: OnceLock<ResolvedAction>,
    pub semantic: Option<Arc<work::SemanticBinding>>,
    pub hold: Option<HoldSpec>,
    pub dispatch: OnceLock<crate::surface::external::Dispatch>,
    pub release: tokio_util::sync::CancellationToken,
    pub phase: Mutex<HoldState>,
    pub reconciled: tokio::sync::Notify,
}

impl Attempt {
    pub fn new(step: StepRef, effect: Effect, evidence: EvidenceRefs, deadline: Instant) -> Self {
        Self {
            step,
            effect,
            deadline,
            hold: None,
            dispatch: OnceLock::new(),
            release: Default::default(),
            phase: Mutex::new(HoldState::Free),
            reconciled: Default::default(),
            bound: OnceLock::new(),
            resolved: OnceLock::new(),
            semantic: None,
            progress: Mutex::new(Progress {
                evidence,
                dispatch: DispatchDisposition::NotDispatched,
                decision: None,
                defer_proposal: false,
                refusal: None,
                received: None,
                application: None,
                held: None,
            }),
        }
    }

    pub fn refuse(&self, code: RefusalCode) -> ControlError {
        let mut p = self.progress.lock().unwrap();
        let code = *p.refusal.get_or_insert(code);
        if p.dispatch == DispatchDisposition::Dispatched {
            p.dispatch = DispatchDisposition::Partial;
        }
        ControlError::InvalidRequest(code.label().into())
    }

    pub fn mark(&self, id: u64, dispatch: DispatchDisposition) {
        let mut p = self.progress.lock().unwrap();
        if !matches!(
            dispatch,
            DispatchDisposition::AlreadySatisfied | DispatchDisposition::NotDispatched
        ) {
            p.evidence.dispatched_against = self.bound.get().and_then(|b| {
                Some(ObservationRef {
                    surface_id: b.request().target.observation.surface_id,
                    observation_id: id.try_into().ok()?,
                })
            });
        }
        p.dispatch = dispatch;
    }
}

impl RefusalCode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ConfirmationUnavailable => crate::ui_copy::ERR_REVIEW_UNAVAILABLE,
            Self::PolicyDenied => "policy_denied",
            Self::PolicyUnavailable => "policy_unavailable",
            Self::StaleTarget => "stale_target",
            Self::EntryEvidenceRequired => "entry_evidence_required",
            Self::ProtectedEntry => "protected_entry",
            Self::PreflightUnavailable => "preflight_unavailable",
            Self::InputUnavailable => "input_unavailable",
            Self::AdapterUnavailable => "adapter_unavailable",
            Self::ObservationExpired => "observation_expired",
            Self::StreamStalled => "stream_stalled",
            Self::SurfaceRevoked => "surface_revoked",
            _ => "stale_context",
        }
    }
}

pub(super) fn window_geometry(
    desktop: &dyn DesktopBackend,
    frame: &Observation,
) -> Option<WindowGeometry> {
    let outer_bounds = frame.active_window.as_ref()?.bounds?;
    Some(WindowGeometry {
        outer_bounds,
        visible_frame_bounds: desktop
            .window_geometry(frame.observation_id)
            .filter(|geometry| geometry.outer_bounds == outer_bounds)
            .and_then(|geometry| geometry.visible_frame_bounds),
    })
}

const fn review_rejection_for_refusal(code: RefusalCode) -> ReviewRejection {
    match code {
        RefusalCode::EntryEvidenceRequired | RefusalCode::ProtectedEntry => {
            ReviewRejection::EntryBlocked
        }
        RefusalCode::StaleTarget => ReviewRejection::TargetChanged,
        _ => ReviewRejection::AuthorityLost,
    }
}

fn frame_age_ms(captured_at: Instant) -> u64 {
    captured_at.elapsed().as_millis().min(u64::MAX as u128) as u64
}

#[cfg(test)]
fn frame_invalidated_by_physical_input(
    hook_active: bool,
    last_physical_ms: u64,
    last_injected_ms: u64,
    now_ms: u64,
    captured_age_ms: u64,
) -> bool {
    crate::control::physical_gate::check_physical_window(
        hook_active,
        last_physical_ms,
        last_injected_ms,
        now_ms,
        captured_age_ms,
    )
}

impl Work {
    pub(super) async fn hit_window(
        &self,
        point: (i32, i32),
        window: &WindowIdentity,
    ) -> Result<Option<WindowIdentity>, RefusalCode> {
        let desktop = self.desktop.clone();
        let window = window.clone();
        let task = tokio::task::spawn_blocking(move || desktop.hit_window(point, &window));
        tokio::select! { biased;
            _ = self.ctx.cancellation_token.cancelled() => Err(RefusalCode::StaleContext),
            result = tokio::time::timeout_at(self.ctx.deadline.min(Instant::now()+crate::subprocess::STATELESS_TIMEOUT),task)
                => result.ok().and_then(Result::ok).ok_or(RefusalCode::PreflightUnavailable),
        }
    }

    pub async fn target(
        &self,
        frame: &Observation,
        anchor: Option<(i32, i32)>,
    ) -> Result<TargetBinding, ControlError> {
        let foreground = self.desktop.window_identity(frame);
        let geometry = window_geometry(self.desktop.as_ref(), frame);
        let hit = if let (Some(point), Some(window)) = (anchor, foreground.as_ref()) {
            self.hit_window(point, window)
                .await
                .map_err(|code| self.attempt.as_ref().unwrap().refuse(code))?
        } else {
            None
        };
        let binding = self.binding.reference;
        Ok(TargetBinding {
            observation: ObservationRef {
                surface_id: binding.surface_id,
                observation_id: frame
                    .observation_id
                    .try_into()
                    .map_err(|_| DesktopError::StaleObservation(0))?,
            },
            evidence: SurfaceEvidence {
                binding,
                topology_revision: self.topology,
                layout_revision: self
                    .desktop
                    .layout_revision(frame.observation_id)
                    .unwrap_or(self.topology),
                source_revision: self.desktop.source_revision(frame.observation_id),
                foreground,
                geometry,
                hit,
            },
            anchor,
        })
    }

    pub async fn evaluate(
        &self,
        frame: &Observation,
        pin: &ResolvedAction,
    ) -> Result<PolicyDecision, ControlError> {
        let a = self.attempt.as_ref().expect("admitted step");
        if let Some(bound) = a.bound.get() {
            return Ok(bound.decision());
        }
        let anchor = match pin.step {
            ResolvedStep::Move(t)
            | ResolvedStep::Click { target: t, .. }
            | ResolvedStep::Scroll { target: t, .. }
            | ResolvedStep::Drag { from: t, .. } => Some(t.point),
            _ => None,
        };
        let target = self.target(frame, anchor).await?;
        let action = if a.effect == Effect::ExternalInput {
            PolicyAction::External(
                pin.gesture(a.hold.as_ref())
                    .ok_or_else(|| a.refuse(RefusalCode::InputUnavailable))?,
            )
        } else if let Some(hold) = &a.hold {
            PolicyAction::Hold(hold.clone())
        } else {
            PolicyAction::Native(pin.step.clone())
        };
        let entry = self
            .entry
            .as_ref()
            .map(|v| self.policy.entry(v, target.evidence.foreground.clone()));
        if let Some(TextEntryEvidence::UnknownFocus {
            application,
            window_id,
        }) = &self.entry
            && !target
                .evidence
                .foreground
                .as_ref()
                .is_some_and(|w| w.id == *window_id && w.app.as_ref() == Some(application))
        {
            return Err(ControlError::ReviewRejected(ReviewRejection::FocusChanged));
        }
        let destination = if let ResolvedStep::FocusWindow(query) = &pin.step
            && (!self.policy.gate.settings.allowed_apps.is_empty()
                || self.policy.gate.settings.external.is_some())
            && let Some(windows) = self.wait(self.desktop.list_windows()).await?
            && let crate::desktop::FocusMatch::Unique(w) =
                crate::desktop::focus::pick_focus_window(&windows, query)
        {
            Some(WindowIdentity {
                id: w.id.clone(),
                app: w.app.clone(),
                process_id: None,
                lifetime: None,
            })
        } else {
            None
        };
        {
            let mut p = a.progress.lock().unwrap();
            p.evidence.entry = entry.as_ref().map(|v| v.sample);
            p.evidence.proposed_from.get_or_insert(target.observation);
        }
        let request = PolicyRequest {
            step: a.step.clone(),
            action,
            target,
            destination,
            entry,
            expires_at: a.deadline,
        };
        let decision = self.policy.gate.evaluate(
            &mut self.policy.state.lock().unwrap(),
            request,
            Some(Arc::new(crate::subprocess::OsSupervisor)),
            self.ctx.cancellation_token.clone(),
        );
        let bound = decision.await;
        let decision = bound.decision();
        let _ = a.bound.set(bound);
        let full_override = self.permission_mode.is_full()
            && self.ctx.execution_mode == ExecutionMode::Standard
            && matches!(
                decision,
                PolicyDecision::RequireReview { .. }
                    | PolicyDecision::Deny(
                        PolicyReason::ProtectedEntry | PolicyReason::EntryEvidenceRequired
                    )
            );
        let effective = if full_override {
            PolicyDecision::Pass
        } else {
            decision
        };
        a.progress.lock().unwrap().decision = Some(effective);
        if let PolicyDecision::Deny(reason) = effective {
            return Err(a.refuse(reason.refusal_code()));
        }
        Ok(effective)
    }

    pub async fn recheck_policy_target(&self, frame: &Observation) -> Result<(), ControlError> {
        let Some(a) = &self.attempt else {
            return Ok(());
        };
        let bound = a.bound.get().ok_or(ControlError::ReviewRejected(
            ReviewRejection::EvidenceUnavailable,
        ))?;
        let mut live = bound.request().clone();
        live.target.evidence = self.target(frame, live.target.anchor).await?.evidence;
        let allow_full_override =
            self.permission_mode.is_full() && self.ctx.execution_mode == ExecutionMode::Standard;
        match self
            .policy
            .gate
            .recheck(&mut self.policy.state.lock().unwrap(), bound, &live)
        {
            Ok(PolicyDecision::Deny(reason)) => {
                let code = reason.refusal_code();
                a.progress.lock().unwrap().decision = Some(PolicyDecision::Deny(reason));
                a.refuse(code);
                Err(ControlError::ReviewRejected(review_rejection_for_refusal(
                    code,
                )))
            }
            Ok(decision @ PolicyDecision::RequireReview { .. })
                if bound.decision() == PolicyDecision::Pass && !allow_full_override =>
            {
                a.progress.lock().unwrap().decision = Some(decision);
                a.refuse(RefusalCode::StaleContext);
                Err(ControlError::ReviewRejected(ReviewRejection::AuthorityLost))
            }
            Ok(_) => Ok(()),
            Err(code) => {
                a.refuse(code);
                Err(ControlError::ReviewRejected(review_rejection_for_refusal(
                    code,
                )))
            }
        }
    }

    pub async fn preflight(
        &self,
        frame: &Observation,
        anchor: Option<(i32, i32)>,
    ) -> Result<TargetBinding, ControlError> {
        let a = self.attempt.as_ref().expect("admitted step");
        let bound = a
            .bound
            .get()
            .ok_or_else(|| a.refuse(RefusalCode::StaleContext))?;
        let mut live = bound.request().clone();
        let target = self.target(frame, anchor).await?;
        if self.desktop.binding() != self.binding {
            return Err(a.refuse(RefusalCode::SurfaceRevoked));
        }
        // Captures used to recheck a pin are not new proposals.
        live.target.evidence.clone_from(&target.evidence);
        if self.binding.kind != SurfaceKind::Native
            && frame.captured_at.elapsed() > EXTERNAL_EVIDENCE_MAX_AGE
        {
            return Err(a.refuse(RefusalCode::ObservationExpired));
        }
        // Launching a new app or opening a URL does not target the previously
        // captured foreground window, so a foreground change (e.g. browser opening
        // after `open_url`) must not reject a subsequent `launch_app` as `stale_target`.
        let targets_window = a
            .resolved
            .get()
            .is_none_or(|r| r.step.targets_existing_window())
            && !matches!(
                &live.action,
                crate::control::policy::PolicyAction::Native(step) if !step.targets_existing_window()
            );
        if targets_window && a.effect.requires_target_preflight() {
            let captured_age_ms = frame_age_ms(frame.captured_at);
            if crate::control::physical_gate::is_recent_physical_input(captured_age_ms) {
                return Err(a.refuse(RefusalCode::ObservationExpired));
            }
        }
        if targets_window && a.effect.requires_target_preflight() && self.binding.kind == SurfaceKind::Native {
            match self
                .wait(async { Ok::<_, DesktopError>(self.desktop.preflight(&target).await) })
                .await?
            {
                CheckResult::Changed => return Err(a.refuse(RefusalCode::StaleTarget)),
                CheckResult::Unavailable => return Err(a.refuse(RefusalCode::PreflightUnavailable)),
                CheckResult::Matched => {}
            }
        }
        if live.action.requires_entry_check() {
            live.entry = Some(
                TextEntryEvidence::with_probe(async {
                    let current = self.wait(self.desktop.text_entry_evidence()).await?;
                    Ok::<_, ControlError>(
                        self.policy
                            .entry(&current, target.evidence.foreground.clone()),
                    )
                })
                .await?,
            );
        }
        if targets_window && anchor != live.target.anchor && !self.continuous {
            return Err(a.refuse(RefusalCode::StaleTarget));
        }
        let allow_full_override =
            self.permission_mode.is_full() && self.ctx.execution_mode == ExecutionMode::Standard;
        let rechecked =
            self.policy
                .gate
                .recheck(&mut self.policy.state.lock().unwrap(), bound, &live);
        match rechecked {
            Ok(PolicyDecision::Deny(reason)) => {
                a.progress.lock().unwrap().decision = Some(PolicyDecision::Deny(reason));
                Err(a.refuse(reason.refusal_code()))
            }
            Ok(decision @ PolicyDecision::RequireReview { .. })
                if bound.decision() == PolicyDecision::Pass && !allow_full_override =>
            {
                a.progress.lock().unwrap().decision = Some(decision);
                Err(a.refuse(RefusalCode::StaleContext))
            }
            Ok(_) => Ok(target),
            Err(RefusalCode::ProtectedEntry | RefusalCode::EntryEvidenceRequired)
                if allow_full_override =>
            {
                Ok(target)
            }
            Err(code) => Err(a.refuse(code)),
        }
    }
}

impl ResolvedAction {
    pub(super) fn gesture(&self, hold: Option<&HoldSpec>) -> Option<SurfaceGesture> {
        if let Some(spec) = hold {
            return Some(SurfaceGesture::Hold(spec.clone()));
        }
        let norm =
            |t: ResolvedTarget| NormPoint::from_pixel(self.bounds, t.point.0, t.point.1).ok();
        Some(match &self.step {
            ResolvedStep::Move(t) => SurfaceGesture::Move { point: norm(*t)? },
            ResolvedStep::Click {
                target,
                button,
                count,
            } => SurfaceGesture::Click {
                point: norm(*target)?,
                button: *button,
                count: *count,
            },
            ResolvedStep::Scroll { target, delta } => SurfaceGesture::Scroll {
                target: norm(*target)?,
                delta: *delta,
            },
            ResolvedStep::Drag { from, to } => SurfaceGesture::Drag {
                from: norm(*from)?,
                to: norm(*to)?,
                button: MouseButton::Left,
            },
            ResolvedStep::Key { chord } => SurfaceGesture::Key {
                chord: chord.clone(),
            },
            ResolvedStep::Text(t) => SurfaceGesture::Text(t.clone()),
            _ => return None,
        })
    }
}

/// Wait for a UI/window change event up to `timeout`, returning immediately
/// when the event reports `true` instead of sleeping the full fixed interval.
pub async fn verify_by_event<F>(timeout: Duration, wait_event: F) -> bool
where
    F: std::future::Future<Output = bool>,
{
    tokio::time::timeout(timeout, wait_event)
        .await
        .unwrap_or(false)
}

/// Attempt event-driven verification when an event source is available,
/// returning `false` cleanly when none exists or on timeout so callers fall
/// back to visual/OS verification without retrying input.
pub(super) async fn verify_with_optional_event<F>(
    timeout: Duration,
    event_source: Option<F>,
) -> bool
where
    F: std::future::Future<Output = bool>,
{
    match event_source {
        Some(wait_event) => verify_by_event(timeout, wait_event).await,
        None => false,
    }
}

#[cfg(test)]
mod verify_tests {
    use super::*;

    #[tokio::test]
    async fn verify_by_event_returns_immediately_on_match() {
        let start = Instant::now();
        let ok = verify_by_event(Duration::from_millis(500), async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            true
        })
        .await;
        assert!(ok);
        assert!(
            start.elapsed() < Duration::from_millis(250),
            "should return early instead of sleeping full timeout"
        );
    }

    #[tokio::test]
    async fn verify_by_event_returns_false_on_timeout() {
        let ok = verify_by_event(Duration::from_millis(30), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            true
        })
        .await;
        assert!(!ok);
    }

    #[tokio::test]
    async fn verify_with_optional_event_handles_none_and_match() {
        assert!(
            !verify_with_optional_event::<std::future::Pending<bool>>(
                Duration::from_millis(10),
                None
            )
            .await
        );
        assert!(verify_with_optional_event(Duration::from_millis(200), Some(async { true })).await);
    }
}

#[cfg(test)]
mod recheck_tests {
    use super::*;
    use crate::{
        control::policy::{ActionClass, ReviewReason, ReviewSource},
        desktop::{FakeDesktop, WindowInfo},
        models::{
            Ctx,
            routing::{RoutingConfig, build_models},
        },
        overlay::FakeOverlay,
    };

    async fn setup_work(
        step: ResolvedStep,
        entry: Option<TextEntryEvidence>,
    ) -> (Arc<FakeDesktop>, Work, Observation) {
        let desktop = Arc::new(FakeDesktop::new());
        let overlay = Arc::new(FakeOverlay::new());
        let cfg = ControlConfig::default();
        let policy = Arc::new(Policy::new(&cfg, desktop.as_ref()));
        let models = build_models(&RoutingConfig::default()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let attempt = Arc::new(Attempt::new(
            StepRef {
                origin: ProposalOrigin {
                    session_id: "recheck-session".into(),
                    epoch: ExecutionEpoch(1),
                    generation_id: 1,
                    turn_id: 1,
                },
                proposal_id: 1,
                step_index: 0,
            },
            Effect::DesktopInput,
            EvidenceRefs::default(),
            deadline,
        ));
        let frame = desktop.observe(CaptureRequest::default()).await.unwrap();
        let work = Work {
            ctx: Ctx {
                budget: None,
                memory: cfg.memory.clone(),
                execution_mode: ExecutionMode::Standard,
                command_origin: None,
                session_id: "recheck-session".into(),
                generation_id: 1,
                deadline,
                cancellation_token: tokio_util::sync::CancellationToken::new(),
            },
            attempt: Some(attempt),
            binding: desktop.binding(),
            topology: 1,
            semantic: None,
            policy,
            permission_mode: PermissionMode::Ask,
            action_source: ActionSource::Model,
            typed_input: Arc::new(Mutex::new(permission::TypedInputGuard::default())),
            telemetry_sink: None,
            session_id: "recheck-session".into(),
            pacing: cfg.pacing,
            post_action: PostAction::Automatic,
            entry,
            desktop: desktop.clone(),
            verify: models.verify,
            motor: models.motor,
            decider: models.decider,
            decider_calls_saved: 0,
            continuous: false,
            marker: None,
            location: None,
            overlay,
            capture_request: CaptureRequest::default(),
            client_frame: false,
            last: Some(frame.clone()),
            last_click: Arc::new(Mutex::new(None)),
        };
        let pin = ResolvedAction {
            observation_id: frame.observation_id,
            bounds: frame.bounds,
            step,
        };
        assert_eq!(
            work.evaluate(&frame, &pin).await.unwrap(),
            PolicyDecision::Pass
        );
        (desktop, work, frame)
    }

    #[tokio::test]
    async fn preflight_and_recheck_refuse_policy_escalation_to_deny_and_record_outcome() {
        let click = ResolvedStep::Click {
            target: ResolvedTarget {
                point: (100, 100),
                bounds: None,
            },
            button: MouseButton::Left,
            count: 1,
        };
        let (_desktop, work, frame) = setup_work(click, None).await;
        work.policy
            .state
            .lock()
            .unwrap()
            .config
            .denied_apps
            .push("Fake".into());

        let pre = work.preflight(&frame, Some((100, 100))).await;
        assert!(
            matches!(pre, Err(ControlError::InvalidRequest(ref msg)) if msg == "policy_denied")
        );
        let attempt = work.attempt.as_ref().unwrap();
        assert_eq!(
            attempt.progress.lock().unwrap().refusal,
            Some(RefusalCode::PolicyDenied)
        );
        let target_recheck = work.recheck_policy_target(&frame).await;
        assert!(matches!(
            target_recheck,
            Err(ControlError::ReviewRejected(ReviewRejection::AuthorityLost))
        ));
    }

    #[tokio::test]
    async fn preflight_and_recheck_refuse_escalation_from_pass_to_review() {
        let click = ResolvedStep::Click {
            target: ResolvedTarget {
                point: (100, 100),
                bounds: None,
            },
            button: MouseButton::Left,
            count: 1,
        };
        let (_desktop, work, frame) = setup_work(click, None).await;
        work.policy
            .state
            .lock()
            .unwrap()
            .config
            .review_actions
            .push(ActionClass::Click);

        let pre = work.preflight(&frame, Some((100, 100))).await;
        assert!(
            matches!(pre, Err(ControlError::InvalidRequest(ref msg)) if msg == "stale_context")
        );
        let expected = PolicyDecision::RequireReview {
            source: ReviewSource::LocalPolicy,
            reason: ReviewReason::ActionRestricted,
        };
        {
            let p = work.attempt.as_ref().unwrap().progress.lock().unwrap();
            assert_eq!(p.decision, Some(expected));
            assert_eq!(p.refusal, Some(RefusalCode::StaleContext));
        }

        let target_recheck = work.recheck_policy_target(&frame).await;
        assert!(matches!(
            target_recheck,
            Err(ControlError::ReviewRejected(ReviewRejection::AuthorityLost))
        ));
    }

    #[tokio::test]
    async fn preflight_refuses_changed_foreground_via_recheck() {
        let click = ResolvedStep::Click {
            target: ResolvedTarget {
                point: (100, 100),
                bounds: None,
            },
            button: MouseButton::Left,
            count: 1,
        };
        let (desktop, work, _frame) = setup_work(click, None).await;
        desktop.set_active_window(Some(WindowInfo {
            id: "other".into(),
            title: "Other".into(),
            app: Some("OtherApp".into()),
            editable: None,
            bounds: None,
        }));
        let changed = desktop.observe(CaptureRequest::default()).await.unwrap();
        let pre = work.preflight(&changed, Some((100, 100))).await;
        assert!(matches!(pre, Err(ControlError::InvalidRequest(ref msg)) if msg == "stale_target"));
        assert_eq!(
            work.attempt
                .as_ref()
                .unwrap()
                .progress
                .lock()
                .unwrap()
                .refusal,
            Some(RefusalCode::StaleTarget)
        );
    }

    #[tokio::test]
    async fn check_entry_records_policy_refusal_on_recheck_denial() {
        let (_desktop, work, _frame) = setup_work(
            ResolvedStep::Text("hello".into()),
            Some(TextEntryEvidence::Clear),
        )
        .await;
        work.policy
            .state
            .lock()
            .unwrap()
            .config
            .denied_apps
            .push("Fake".into());
        let attempt = work.attempt.as_ref().unwrap();
        assert_eq!(
            work.policy.check_entry(
                attempt,
                &TextEntryEvidence::Clear,
                &TextEntryEvidence::Clear
            ),
            Err(ReviewRejection::EntryBlocked)
        );
        assert_eq!(
            attempt.progress.lock().unwrap().refusal,
            Some(RefusalCode::PolicyDenied)
        );
    }

    #[test]
    fn fresh_frame_requirement_rejects_physical_input_after_capture() {
        // Frame captured at t=100, physical press at t=150, check at t=200 (age=100ms).
        assert!(frame_invalidated_by_physical_input(
            true, 150, 0, 200, 100
        ));
        // Fresh frame captured at t=170 after physical press at t=150 (age=30ms).
        assert!(!frame_invalidated_by_physical_input(
            true, 150, 0, 200, 30
        ));
        // Hook inactive does not invalidate frames.
        assert!(!frame_invalidated_by_physical_input(
            false, 150, 0, 200, 100
        ));
    }
}
