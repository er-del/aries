//! One in-flight operation. Only the owner polls this future, so cancellation
//! never leaves a detached task able to inject input into a later generation.
use futures::future::BoxFuture;
use std::future::Future;
use tokio_util::sync::CancellationToken;

#[cfg(target_os = "linux")]
use crate::desktop::xdg::resolve_launch_target;
use crate::{
    desktop::{
        FocusMatch, InterventionSource, Primitive, TextEntryEvidence, focus::pick_focus_window,
    },
    models::{Check, Ctx, Decider, Motor, MotorGoal, OsPredicate, Verify, motor::telemetry},
    overlay::{
        ConfirmPreview, HudContext, HudPresentation, PillState, ReviewPrompt, Scene,
        TrustedPresentation,
    },
};

use super::owner::session::Location;
use super::*;

pub(super) struct SemanticBinding {
    pub source: crate::host::observation::SemanticSource,
    pub sample: crate::desktop::SemanticSnapshot,
    pub geometry: Option<crate::desktop::WindowGeometry>,
    pub monitors: Vec<crate::desktop::MonitorInfo>,
}

impl Update {
    pub(super) fn node_ids(&self) -> impl Iterator<Item = u64> {
        let targets = match self {
            Self::Ready(
                Action::Move { target }
                | Action::Click { target, .. }
                | Action::Scroll { target, .. }
                | Action::Inspect {
                    target: Some(target),
                },
            ) => [Some(target), None],
            Self::Ready(Action::Drag { from, to }) => [Some(from), Some(to)],
            _ => [None, None],
        };
        targets.into_iter().filter_map(|target| match target {
            Some(Target::Node(id)) => Some(*id),
            _ => None,
        })
    }
}

pub(super) struct ExecutedClickMeta {
    pub app: String,
    pub window_id: String,
    pub window_title: String,
    pub window_bounds: Rect,
    pub screen_point: (i32, i32),
    pub button: MouseButton,
    pub count: u8,
    pub patch: crate::memory::PatchSignature,
}

pub(super) struct Work {
    pub ctx: Ctx,
    pub attempt: Option<Arc<execution::Attempt>>,
    pub binding: SurfaceBinding,
    pub topology: u64,
    pub semantic: Option<Arc<SemanticBinding>>,
    pub policy: Arc<execution::Policy>,
    pub permission_mode: PermissionMode,
    pub action_source: ActionSource,
    pub typed_input: Arc<std::sync::Mutex<permission::TypedInputGuard>>,
    pub telemetry_sink: Option<Arc<dyn crate::telemetry::TelemetrySink>>,
    pub session_id: String,
    pub pacing: ActionPacing,
    pub post_action: PostAction,
    pub entry: Option<TextEntryEvidence>,
    pub desktop: Arc<dyn DesktopBackend>,
    pub verify: Arc<dyn Verify>,
    pub motor: Arc<dyn Motor>,
    pub decider: Arc<dyn Decider>,
    pub decider_calls_saved: u64,
    pub continuous: bool,
    pub marker: Option<OverlayShape>,
    pub location: Option<Location>,
    pub overlay: Arc<dyn Overlay>,
    pub capture_request: CaptureRequest,
    /// Client captures return to their own slot and never become Brain feedback.
    pub client_frame: bool,
    pub last: Option<Observation>,
    pub last_click: Arc<std::sync::Mutex<Option<ExecutedClickMeta>>>,
}

// A sequence of inconclusive tool results must not drive an unbounded
// re-plan / re-apply loop, even if the model varies its proposed coordinates.
#[derive(Default)]
pub(super) struct VerifyBudget {
    misses: u8,
}

impl VerifyBudget {
    pub fn exhausted(&mut self, result: &Result<ResultMsg, ControlError>) -> bool {
        match result {
            Ok(ResultMsg::Verified(Evidence {
                verdict: Verdict::Confirmed { .. },
                ..
            })) => self.misses = 0,
            Ok(ResultMsg::Verified(_) | ResultMsg::AppliedUnverified { .. }) => self.misses += 1,
            _ => return false,
        }
        self.misses >= 3
    }
}

fn resolve_node_in_cache(
    cache: &mut crate::desktop::semantic::ElementCache,
    key: crate::desktop::semantic::SemanticCacheKey,
    expected_surface: SurfaceBindingRef,
    expected_topology: u64,
    sample: &crate::desktop::SemanticSnapshot,
    id: u64,
    screen: Rect,
) -> Result<(NormPoint, Rect), RefusalCode> {
    // Invalidate stale surface entries before lookup so stale revisions/windows fail closed.
    let _ = cache.get_bound_or_invalidate(&key)?;
    if cache.get_bound(&key)?.is_none() {
        if sample.binding != expected_surface || sample.topology_revision != expected_topology {
            return Err(RefusalCode::StaleContext);
        }
        cache.store_snapshot(key.clone(), sample)?;
    }
    let element = cache
        .find_node_bound(&key, id)?
        .ok_or(RefusalCode::StaleTarget)?;
    let bounds = element.bounds.ok_or(RefusalCode::StaleTarget)?;
    let center =
        crate::models::motor::center(bounds, screen).map_err(|_| RefusalCode::StaleTarget)?;
    Ok((center, bounds))
}

#[allow(clippy::too_many_arguments)]
fn resolve_query_in_cache_or_ocr(
    cache: &mut crate::desktop::semantic::ElementCache,
    key: Option<crate::desktop::semantic::SemanticCacheKey>,
    expected_surface: SurfaceBindingRef,
    expected_topology: u64,
    sample: Option<&crate::desktop::SemanticSnapshot>,
    frame: &Observation,
    query: &str,
    screen: Rect,
    ocr: Option<&dyn crate::desktop::semantic::Ocr>,
) -> Result<Option<(NormPoint, Rect, telemetry::GroundingMethod)>, RefusalCode> {
    if let Some(sample) = sample {
        let key = key.ok_or(RefusalCode::StaleContext)?;
        let _ = cache.get_bound_or_invalidate(&key)?;
        if cache.get_bound(&key)?.is_none() {
            if sample.binding != expected_surface || sample.topology_revision != expected_topology {
                return Err(RefusalCode::StaleContext);
            }
            cache.store_snapshot(key.clone(), sample)?;
        }
        if let Some(element) = cache.find_label_bound(&key, query)?
            && let Some(bounds) = element.bounds
        {
            let center = crate::models::motor::center(bounds, screen)
                .map_err(|_| RefusalCode::StaleTarget)?;
            return Ok(Some((center, bounds, telemetry::GroundingMethod::Query)));
        }
    }
    if let Some(engine) = ocr
        && let Ok(Some(matched)) =
            crate::desktop::semantic::ocr::find_label_in_observation(engine, frame, query)
        && matched.observation_id == frame.observation_id
    {
        // OCR text is untrusted screen data wrapped by `UntrustedText::ocr`;
        // it only supplies a candidate coordinate, never permission authority.
        let _untrusted: &crate::context::UntrustedText = &matched.label;
        return Ok(Some((
            matched.center_norm,
            matched.source_bounds,
            telemetry::GroundingMethod::Ocr,
        )));
    }
    Ok(None)
}

impl Work {
    fn semantic_cache_key(
        &self,
        frame: &Observation,
    ) -> Option<crate::desktop::semantic::SemanticCacheKey> {
        let layout_revision = self
            .desktop
            .layout_revision(frame.observation_id)
            .unwrap_or(self.topology);
        if let Some(binding) = &self.semantic {
            Some(crate::desktop::semantic::SemanticCacheKey::from_parts(
                frame.observation_id,
                self.binding.reference,
                &binding.sample.window,
                self.topology,
                layout_revision,
            ))
        } else {
            crate::desktop::semantic::SemanticCacheKey::from_observation(
                frame,
                self.binding.reference,
                self.topology,
                layout_revision,
            )
        }
    }

    /// Resolve a semantic node ID through [`crate::desktop::semantic::ElementCache`],
    /// enforcing revision/identity validation and protected-control refusal.
    pub(super) fn resolve_node_with_cache(
        &self,
        cache: &mut crate::desktop::semantic::ElementCache,
        frame: &Observation,
        id: u64,
        screen: Rect,
    ) -> Result<(NormPoint, Rect), RefusalCode> {
        let binding = self.semantic.as_ref().ok_or(RefusalCode::StaleContext)?;
        let key = self
            .semantic_cache_key(frame)
            .ok_or(RefusalCode::StaleContext)?;
        resolve_node_in_cache(
            cache,
            key,
            self.binding.reference,
            self.topology,
            &binding.sample,
            id,
            screen,
        )
    }

    /// Resolve a `Target::Query` label first through revision-bound
    /// [`crate::desktop::semantic::ElementCache`], then via offline OCR bound to
    /// the same fresh observation (with untrusted provenance envelopes).
    pub(super) fn resolve_query_with_fallbacks(
        &self,
        cache: &mut crate::desktop::semantic::ElementCache,
        frame: &Observation,
        query: &str,
        screen: Rect,
        ocr: Option<&dyn crate::desktop::semantic::Ocr>,
    ) -> Result<Option<(NormPoint, Rect, telemetry::GroundingMethod)>, RefusalCode> {
        resolve_query_in_cache_or_ocr(
            cache,
            self.semantic_cache_key(frame),
            self.binding.reference,
            self.topology,
            self.semantic.as_ref().map(|b| &b.sample),
            frame,
            query,
            screen,
            ocr,
        )
    }

    /// Node numbers are local to a traversal. They are never motor queries.
    pub(super) fn node_location(
        &self,
        id: u64,
        screen: Rect,
    ) -> Result<(NormPoint, Rect), RefusalCode> {
        let binding = self.semantic.as_ref().ok_or(RefusalCode::StaleContext)?;
        if binding.sample.binding != self.binding.reference
            || binding.sample.topology_revision != self.topology
        {
            return Err(RefusalCode::StaleContext);
        }
        let key = crate::desktop::semantic::SemanticCacheKey::from_parts(
            0,
            self.binding.reference,
            &binding.sample.window,
            self.topology,
            self.topology,
        );
        let mut cache = crate::desktop::semantic::ElementCache::new();
        cache.store_snapshot(key.clone(), &binding.sample)?;
        let element = cache
            .find_node_bound(&key, id)?
            .ok_or(RefusalCode::StaleTarget)?;
        let bounds = element.bounds.ok_or(RefusalCode::StaleTarget)?;
        let center =
            crate::models::motor::center(bounds, screen).map_err(|_| RefusalCode::StaleTarget)?;
        Ok((center, bounds))
    }

    /// Re-sample off the input loop, before policy and again after confirmation.
    /// The press edge still uses only the ordinary lightweight native preflight.
    pub(super) async fn check_nodes(
        &self,
        update: &Update,
        frame: &Observation,
    ) -> Result<bool, RefusalCode> {
        use RefusalCode::{ProtectedEntry, StaleContext, StaleTarget};
        let binding = self.semantic.as_ref().ok_or(StaleContext)?;
        let sample = &binding.sample;
        if self.binding.kind != SurfaceKind::Native
            || sample.binding != self.binding.reference
            || sample.topology_revision != self.topology
            || frame.monitors != binding.monitors
        {
            return Err(StaleContext);
        }
        let window = binding.geometry.ok_or(StaleTarget)?;
        if self.desktop.window_identity(frame).as_ref() != Some(&sample.window)
            || execution::window_geometry(self.desktop.as_ref(), frame) != Some(window)
        {
            return Err(StaleTarget);
        }
        let mut node_cache = crate::desktop::semantic::ElementCache::new();
        for id in update.node_ids() {
            let (center, bounds) =
                self.resolve_node_with_cache(&mut node_cache, frame, id, frame.bounds)?;
            let visible = window.visible_frame_bounds.unwrap_or(window.outer_bounds);
            crate::models::motor::center(bounds, visible).map_err(|_| StaleTarget)?;
            let point = center.to_pixel(frame.bounds).map_err(|_| StaleTarget)?;
            if (!frame.monitors.is_empty()
                && !frame
                    .monitors
                    .iter()
                    .any(|m| m.bounds.contains(point.0, point.1)))
                || self
                    .hit_window(point, &sample.window)
                    .await?
                    .is_some_and(|hit| hit != sample.window)
            {
                return Err(StaleTarget);
            }
        }
        let live = self
            .wait(binding.source.snapshot())
            .await
            .map_err(|_| StaleContext)?;
        if live.sampled_mono_us < sample.sampled_mono_us || live.window != sample.window {
            return Err(StaleTarget);
        }
        let mut review = false;
        for id in update.node_ids() {
            let node = live
                .nodes
                .iter()
                .find(|n| u64::from(n.id) == id)
                .ok_or(StaleTarget)?;
            if node.protected {
                return Err(ProtectedEntry);
            }
            if !sample.nodes.contains(node) {
                return Err(StaleTarget);
            }
            review |= node.name.as_deref().is_some_and(gate::destructive);
        }
        Ok(review)
    }

    // A short advisory call may expire independently of the enclosing action.
    pub(super) async fn decide<T>(
        &self,
        start: impl FnOnce(&dyn Decider, Ctx) -> crate::models::decider::Decision<T>,
    ) -> Result<T, ModelError> {
        let deadline = self
            .ctx
            .deadline
            .min(Instant::now() + Duration::from_millis(2500));
        let token = self.ctx.cancellation_token.child_token();
        let _cancel = token.clone().drop_guard();
        let ctx = Ctx {
            deadline,
            cancellation_token: token,
            ..self.ctx.clone()
        };
        tokio::select! {
            biased;
            _ = self.ctx.cancellation_token.cancelled() => Err(ModelError::Cancelled),
            _ = tokio::time::sleep_until(deadline) => Err(ModelError::DeadlineExceeded),
            result = start(self.decider.as_ref(), ctx) => result,
        }
    }

    pub async fn wait<T, E: Into<ControlError>>(
        &self,
        future: impl Future<Output = Result<T, E>>,
    ) -> Result<T, ControlError> {
        tokio::select! {
            biased;
            _ = self.ctx.cancellation_token.cancelled() => Err(ModelError::Cancelled.into()),
            _ = tokio::time::sleep_until(self.ctx.deadline) => {
                self.ctx.cancellation_token.cancel();
                Err(ModelError::DeadlineExceeded.into())
            }
            result = future => result.map_err(Into::into),
        }
    }

    pub(super) async fn present_review(
        &self,
        mut scene: Scene,
        mut context: HudContext,
        mut prompt: ReviewPrompt,
        preview: Option<ConfirmPreview>,
        ask_action: crate::control::AskAction,
        timeout: Duration,
    ) -> Result<(), ControlError> {
        scene.shapes.clear();
        self.wait(self.overlay.present_trusted(
            scene.clone(),
            context.clone(),
            TrustedPresentation::DesktopReview {
                prompt: prompt.clone(),
                preview: preview.clone(),
                ask_action,
            },
        ))
        .await?;
        // The trusted slot has acknowledged the draw. Synchronize its immutable
        // countdown with the owner, keeping the same target and presentation ID
        // so the native 250 ms settle guard is neither bypassed nor restarted.
        prompt.deadline = Instant::now() + timeout;
        scene.pill = PillState::Reviewing(prompt.clone());
        context.presentation = HudPresentation::Trusted(TrustedPresentation::DesktopReview {
            prompt,
            preview,
            ask_action,
        });
        self.wait(self.overlay.present_hud(scene, context)).await
    }

    pub(super) async fn capture_raw(
        &self,
        request: CaptureRequest,
        stop: Option<&CancellationToken>,
    ) -> Result<Observation, ControlError> {
        if stop.is_some_and(CancellationToken::is_cancelled)
            || self.ctx.cancellation_token.is_cancelled()
        {
            return Err(ModelError::Cancelled.into());
        }
        if Instant::now() >= self.ctx.deadline {
            self.ctx.cancellation_token.cancel();
            return Err(ModelError::DeadlineExceeded.into());
        }
        let observe = async {
            self.wait(self.overlay.hide_for_capture()).await?;
            self.wait(self.desktop.observe(request)).await
        };
        let result = match stop {
            Some(local) => tokio::select! {
                biased;
                _ = local.cancelled() => Err(ModelError::Cancelled.into()),
                frame = observe => frame,
            },
            None => observe.await,
        };
        // Local playback completion must drain restoration without cancelling the command.
        let restored = self.overlay.restore_after_capture().await;
        match result {
            Ok(observation) => {
                restored?;
                Ok(observation)
            }
            Err(ControlError::Model(ModelError::Cancelled))
                if stop.is_some_and(CancellationToken::is_cancelled)
                    && !self.ctx.cancellation_token.is_cancelled() =>
            {
                restored?;
                Err(ModelError::Cancelled.into())
            }
            Err(err) => Err(err),
        }
    }

    pub async fn release_all(&self) -> Result<(), ControlError> {
        let started = Instant::now();
        let result = self.desktop.release_all_inputs().await;
        telemetry::record_release(started.elapsed());
        Ok(result?)
    }

    pub async fn capture(&mut self, request: CaptureRequest) -> Result<Observation, ControlError> {
        let observation = self.capture_raw(request.clone(), None).await?;
        self.capture_request = request;
        self.last = Some(observation.clone());
        Ok(observation)
    }

    pub async fn before(&mut self) -> Result<Observation, ControlError> {
        match &self.last {
            Some(value) => Ok(value.clone()),
            None => self.capture(self.capture_request.clone()).await,
        }
    }

    // A failed refresh after an input cannot leave its original frame current.
    pub async fn after(&mut self, receipt: Receipt) -> Result<Observation, ResultMsg> {
        self.last = None;
        self.capture(self.capture_request.clone())
            .await
            .map_err(|err| ResultMsg::AppliedUnverified {
                receipt,
                reason: format!("Action executed. Capture failed: {err}"),
            })
    }

    pub(super) async fn apply_now(
        &self,
        id: u64,
        primitive: Primitive,
    ) -> Result<Receipt, ControlError> {
        if self.ctx.cancellation_token.is_cancelled() {
            return Err(DesktopError::Cancelled.into());
        }
        if self
            .ctx
            .execution_mode
            .is_stricter_than(ExecutionMode::StepConfirm)
        {
            return Err(ControlError::InvalidRequest(
                "Desktop input disabled".into(),
            ));
        }
        self.apply_edge(id, primitive, None, self.ctx.deadline)
            .await
    }

    pub(super) async fn apply_edge(
        &self,
        id: u64,
        primitive: Primitive,
        press: Option<NormPoint>,
        deadline: Instant,
    ) -> Result<Receipt, ControlError> {
        use DispatchDisposition::*;
        let a = self.attempt.as_ref().ok_or(ControlError::Unavailable)?;
        if a.effect != Effect::DesktopInput || self.binding.kind != SurfaceKind::Native {
            return Err(a.refuse(RefusalCode::InputUnavailable));
        }
        let frame = self
            .last
            .as_ref()
            .ok_or(DesktopError::StaleObservation(id))?;
        let deadline = deadline.min(a.deadline).min(self.ctx.deadline);
        let release = matches!(primitive, Primitive::Release { .. });
        let sampled_move =
            <dyn DesktopBackend>::sample_timing() && matches!(primitive, Primitive::Move { .. });
        let target = |point: NormPoint| -> Result<ResolvedTarget, DesktopError> {
            Ok(ResolvedTarget {
                point: point.to_pixel(frame.bounds)?,
                bounds: None,
            })
        };
        let anchor = match &primitive {
            Primitive::Move { point }
            | Primitive::Click { point, .. }
            | Primitive::Scroll { target: point, .. }
            | Primitive::Drag { from: point, .. } => Some(target(*point)?.point),
            Primitive::Press { .. } => {
                Some(target(press.ok_or(DesktopError::StaleObservation(id))?)?.point)
            }
            _ => None,
        };
        if a.bound.get().is_none() && !release {
            let step = match &primitive {
                Primitive::Move { point } => ResolvedStep::Move(target(*point)?),
                Primitive::Click {
                    point,
                    button,
                    count,
                } => ResolvedStep::Click {
                    target: target(*point)?,
                    button: *button,
                    count: *count,
                },
                Primitive::Drag { from, to, .. } => ResolvedStep::Drag {
                    from: target(*from)?,
                    to: target(*to)?,
                },
                Primitive::Scroll { target: p, delta } => ResolvedStep::Scroll {
                    target: target(*p)?,
                    delta: *delta,
                },
                Primitive::Key { chord } => ResolvedStep::Key {
                    chord: chord.clone(),
                },
                Primitive::Text(text) => ResolvedStep::Text(text.clone()),
                _ => return Err(a.refuse(RefusalCode::StaleContext)),
            };
            self.evaluate(
                frame,
                &ResolvedAction {
                    observation_id: id,
                    bounds: frame.bounds,
                    step,
                },
            )
            .await?;
        }
        let pin = if release || sampled_move {
            None
        } else {
            Some(self.preflight(frame, anchor).await?)
        };
        if !release && (Instant::now() >= deadline || self.ctx.cancellation_token.is_cancelled()) {
            return Err(DesktopError::Cancelled.into());
        }
        let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Defense-in-depth: verify hard blocks and own-window guard immediately
        // before every desktop input call, even if a caller bypassed admission.
        let dispatch_update = match &primitive {
            Primitive::Move { point } => Some(Update::Ready(Action::Move {
                target: Target::Point(*point),
            })),
            Primitive::Click {
                point,
                button,
                count,
            } => Some(Update::Ready(Action::Click {
                target: Target::Point(*point),
                button: *button,
                count: *count,
            })),
            Primitive::Drag { from, to, .. } => Some(Update::Ready(Action::Drag {
                from: Target::Point(*from),
                to: Target::Point(*to),
            })),
            Primitive::Scroll { target, delta } => Some(Update::Ready(Action::Scroll {
                target: Target::Point(*target),
                delta: *delta,
            })),
            Primitive::Key { chord } => Some(Update::Ready(Action::Key {
                chord: chord.clone(),
            })),
            Primitive::Text(text) => Some(Update::Ready(Action::Text(text.clone()))),
            _ => None,
        };
        if let Some(ref du) = dispatch_update {
            let own_point = match &primitive {
                Primitive::Move { point }
                | Primitive::Click { point, .. }
                | Primitive::Scroll { target: point, .. } => point
                    .to_pixel(frame.bounds)
                    .ok()
                    .is_some_and(|(x, y)| self.desktop.is_own_point(x, y)),
                Primitive::Drag { from, to, .. } => {
                    from.to_pixel(frame.bounds)
                        .ok()
                        .is_some_and(|(x, y)| self.desktop.is_own_point(x, y))
                        || to
                            .to_pixel(frame.bounds)
                            .ok()
                            .is_some_and(|(x, y)| self.desktop.is_own_point(x, y))
                }
                _ => false,
            };
            let own_foreground = permission::is_own_window_info(frame.active_window.as_ref());
            let own_target = own_point || own_foreground;
            if let GateDecision::HardBlock(reason) = permission::evaluate_permission_gate(
                self.permission_mode,
                du,
                self.entry.as_ref(),
                own_target,
            ) {
                a.refuse(RefusalCode::PolicyDenied);
                let msg = if own_foreground && !own_point {
                    "Blocked: Aries window is in front — click your target app or use launch_app first."
                } else {
                    reason.message()
                };
                return Err(ControlError::InvalidRequest(msg.into()));
            }
            {
                let mut guard = self.typed_input.lock().unwrap();
                if let Some(reason) = guard.check(du) {
                    a.refuse(RefusalCode::PolicyDenied);
                    return Err(ControlError::InvalidRequest(reason.message().into()));
                }
                guard.record(du);
            }
        }
        let is_win32_live = self
            .desktop
            .capabilities()
            .intervention
            .is_some_and(|i| i.source == InterventionSource::Win32LowLevelHook);
        if is_win32_live && self.desktop.live_foreground_gate() && dispatch_update.is_some() {
            struct WaitReset<'a>(&'a dyn Overlay);
            impl Drop for WaitReset<'_> {
                fn drop(&mut self) {
                    physical_gate::set_waiting_for_user(false);
                    self.0.set_waiting_for_user(false);
                }
            }
            let expected_id = frame.active_window.as_ref().map(|w| w.id.clone());
            let mut notified = false;
            let mut _reset: Option<WaitReset<'_>> = None;
            loop {
                let user_typing =
                    physical_gate::is_user_typing_within(physical_gate::USER_TYPING_QUIET_MS);
                let live_wrong_window = expected_id.as_deref().is_some_and(|exp| {
                    #[cfg(windows)]
                    {
                        crate::desktop::win32::foreground_identity().is_some_and(|(_, live)| {
                            !live.id.eq_ignore_ascii_case(exp)
                                || crate::desktop::win32::is_own_window_id(&live.id)
                        })
                    }
                    #[cfg(not(windows))]
                    {
                        let _ = exp;
                        false
                    }
                });
                if !user_typing && !live_wrong_window {
                    if notified {
                        drop(_reset.take());
                        return Err(a.refuse(RefusalCode::ObservationExpired));
                    }
                    break;
                }
                if !notified {
                    notified = true;
                    _reset = Some(WaitReset(self.overlay.as_ref()));
                    physical_gate::set_waiting_for_user(true);
                    self.overlay.set_waiting_for_user(true);
                }
                self.wait(async {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    Ok::<_, DesktopError>(())
                })
                .await?;
            }
        }
        let action = self.desktop.apply_paced(
            id,
            primitive,
            self.pacing,
            self.ctx.cancellation_token.clone(),
        );
        let result = if let Some(pin) = pin {
            self.wait(<dyn DesktopBackend>::with_target(
                pin,
                deadline,
                sent.clone(),
                action,
            ))
            .await
        } else {
            self.wait(action).await
        };
        match &result {
            Ok(_) => a.mark(id, Dispatched),
            Err(ControlError::Desktop(DesktopError::Preflight(code))) => {
                a.refuse(*code);
                if sent.load(std::sync::atomic::Ordering::Relaxed) {
                    a.mark(id, Partial);
                }
            }
            Err(_) if sent.load(std::sync::atomic::Ordering::Relaxed) => a.mark(id, Partial),
            Err(_) => a.mark(id, Uncertain),
        }
        result
    }

    pub(super) fn record_pointer(
        &mut self,
        frame: &Observation,
        from: Option<NormPoint>,
        to: NormPoint,
    ) -> Result<(), DesktopError> {
        self.location = Some(Location::new(
            frame,
            from.map(|point| point.to_pixel(frame.bounds)).transpose()?,
            to.to_pixel(frame.bounds)?,
        )?);
        Ok(())
    }

    pub async fn apply(
        &mut self,
        frame: &Observation,
        primitive: Primitive,
    ) -> Result<Receipt, ControlError> {
        match primitive {
            Primitive::Move { point }
            | Primitive::Click { point, .. }
            | Primitive::Scroll { target: point, .. } => self.record_pointer(frame, None, point)?,
            Primitive::Drag { from, to, .. } => self.record_pointer(frame, Some(from), to)?,
            _ => {}
        }
        // Record exact pre-click frame patch and clicked screen point for UI memory.
        if let Primitive::Click {
            point,
            button,
            count,
        } = &primitive
            && let Some(active) = frame.active_window.as_ref()
            && let Some(app_name) = active.app.as_deref()
            && let Some(win_bounds) = active.bounds
            && frame.bounds.width > 0
            && frame.bounds.height > 0
        {
            let px = frame
                .bounds
                .x
                .saturating_add((point.x * f64::from(frame.bounds.width)).round() as i32);
            let py = frame
                .bounds
                .y
                .saturating_add((point.y * f64::from(frame.bounds.height)).round() as i32);
            let fx = px - frame.bounds.x;
            let fy = py - frame.bounds.y;
            if let Some(patch) = crate::memory::PatchSignature::capture(
                &frame.frame,
                fx,
                fy,
                crate::memory::PATCH_SIZE,
            ) {
                *self.last_click.lock().unwrap() = Some(ExecutedClickMeta {
                    app: crate::memory::normalize_app(app_name),
                    window_id: active.id.clone(),
                    window_title: active.title.clone(),
                    window_bounds: win_bounds,
                    screen_point: (px, py),
                    button: *button,
                    count: *count,
                    patch,
                });
            }
        }
        // Even a backend returning immediately must give pending takeover events
        // a chance to preempt the next primitive in a burst.
        tokio::task::yield_now().await;
        #[cfg(target_os = "macos")]
        if let Some(focus @ TextEntryEvidence::UnknownFocus { .. }) = self.entry.take() {
            let apply = self.apply_now(frame.observation_id, primitive);
            return crate::desktop::macos::protected::with_reviewed_focus(focus, apply).await;
        }
        self.apply_now(frame.observation_id, primitive).await
    }

    pub(super) async fn resolve(
        &self,
        update: &Update,
        frame: &Observation,
        source: Rect,
    ) -> Result<ResolvedAction, ControlError> {
        let step = match update {
            Update::StillExport => ResolvedStep::StillExport,
            Update::Ready(Action::Move { target }) => {
                ResolvedStep::Move(self.locate(frame, source, target).await?)
            }
            Update::Ready(Action::Click {
                target,
                button,
                count,
            }) => ResolvedStep::Click {
                target: self.locate(frame, source, target).await?,
                button: *button,
                count: *count,
            },
            Update::Ready(Action::Scroll { target, delta }) => ResolvedStep::Scroll {
                target: self.locate(frame, source, target).await?,
                delta: *delta,
            },
            Update::Ready(Action::Drag { from, to }) => ResolvedStep::Drag {
                from: self.locate(frame, source, from).await?,
                to: self.locate(frame, source, to).await?,
            },
            Update::Ready(Action::Key { chord }) => ResolvedStep::Key {
                chord: chord.clone(),
            },
            Update::Ready(Action::Text(text)) => ResolvedStep::Text(text.clone()),
            Update::SemanticAction { intent, target, .. } => {
                match canonical_semantic_intent(intent, target).as_str() {
                    "open_url" => ResolvedStep::OpenUrl(target.clone()),
                    #[cfg(target_os = "linux")]
                    name @ "launch_app" if native::validate_target(name, target).is_ok() => {
                        let id = self.wait(resolve_launch_target(target.clone())).await?;
                        ResolvedStep::LaunchApp(id)
                    }
                    "launch_app" => ResolvedStep::LaunchApp(target.clone()),
                    "focus_window" | "minimize_window" | "close_window" => {
                        ResolvedStep::FocusWindow(target.clone())
                    }
                    "clipboard_paste" if target.is_empty() => ResolvedStep::Key {
                        chord: self.desktop.paste_chord(),
                    },
                    "clipboard_paste" => ResolvedStep::Text(target.clone()),
                    name if name == "click" || gate::destructive(name) => ResolvedStep::Click {
                        target: self
                            .locate(frame, source, &Target::Query(target.clone()))
                            .await?,
                        button: MouseButton::Left,
                        count: 1,
                    },
                    _ => {
                        return Err(ControlError::InvalidRequest(
                            "Unsupported semantic action".into(),
                        ));
                    }
                }
            }
            Update::Block(_) => {
                return Err(ControlError::InvalidRequest(
                    "Action block resolution pending scheduler integration".into(),
                ));
            }
            _ => {
                return Err(ControlError::InvalidRequest(
                    "Unsupported desktop action".into(),
                ));
            }
        };
        Ok(ResolvedAction {
            observation_id: frame.observation_id,
            bounds: frame.bounds,
            step,
        })
    }

    pub(super) async fn refresh_review(
        &mut self,
        before: &Observation,
        pin: &ResolvedAction,
    ) -> Result<(), ControlError> {
        let fresh = self.capture(self.capture_request.clone()).await?;
        gate::recheck(before, &fresh, pin).map_err(ControlError::ReviewRejected)
    }

    async fn drive_fresh(
        &mut self,
        before: &mut Observation,
        goal: MotorGoal,
        pin: Option<&ResolvedAction>,
    ) -> Result<(Receipt, Option<Rect>), ControlError> {
        if let Some(pin) = pin {
            let point = |(x, y)| NormPoint::from_pixel(before.bounds, x, y);
            let primitive = match pin.step {
                ResolvedStep::Move(target) => Primitive::Move {
                    point: point(target.point)?,
                },
                ResolvedStep::Click {
                    target,
                    button,
                    count,
                } => Primitive::Click {
                    point: point(target.point)?,
                    button,
                    count,
                },
                ResolvedStep::Scroll { target, delta } => Primitive::Scroll {
                    target: point(target.point)?,
                    delta,
                },
                ResolvedStep::Drag { from, to } => Primitive::Drag {
                    from: point(from.point)?,
                    to: point(to.point)?,
                    button: MouseButton::Left,
                },
                _ => {
                    return Err(ControlError::ReviewRejected(
                        ReviewRejection::EvidenceUnavailable,
                    ));
                }
            };
            let roi = match pin.step {
                ResolvedStep::Click { target, .. } | ResolvedStep::Scroll { target, .. } => {
                    motion::target_roi(before.bounds, target, None)
                }
                ResolvedStep::Drag { from, to } => {
                    motion::target_roi(before.bounds, from, Some(to))
                }
                _ => None,
            };
            let receipt = self.apply(before, primitive).await?;
            return Ok((receipt, roi));
        }
        if self.continuous
            && motion::needs_continuous_samples(&goal)
            && before.captured_at.elapsed() >= motion::FRAME_PERIOD
        {
            *before = self.capture(self.capture_request.clone()).await?;
        }
        self.drive(before, goal).await
    }

    /// Refresh the live foreground observation whenever `before` appears to
    /// match the requested window (whether `before` came from cache or from
    /// before async `list_windows()`), updating `Owner`'s progress baseline so
    /// subsequent activation compares live pre-activation against post-activation.
    async fn confirm_already_focused(
        &mut self,
        before: &mut Observation,
        before_out: Option<&mut Observation>,
        started_at: Instant,
        matches: impl Fn(&Observation) -> bool,
    ) -> Result<Option<ResultMsg>, ControlError> {
        if !matches(before) {
            return Ok(None);
        }
        *before = self.capture(self.capture_request.clone()).await?;
        if let Some(baseline) = before_out {
            *baseline = before.clone();
        }
        Ok(matches(before).then(|| {
            self.attempt
                .as_ref()
                .unwrap()
                .mark(before.observation_id, DispatchDisposition::AlreadySatisfied);
            ResultMsg::Verified(Evidence {
                observation_id: before.observation_id,
                verdict: Verdict::Confirmed {
                    reason: "Window already focused".into(),
                },
                elapsed: started_at.elapsed(),
            })
        }))
    }

    pub(super) async fn export_still(
        &self,
        settings: crate::config::ScreenshotSettings,
        original: Option<Box<Observation>>,
        mut scene: Scene,
        mut context: HudContext,
    ) -> ResultMsg {
        use crate::i18n::MsgKey::{StillExportFailed, StillExportSaved, StillExportSaving};
        let save = async {
            let source = match original {
                Some(frame) => *frame,
                None => self
                    .capture_raw(self.capture_request.clone(), None)
                    .await
                    .ok()?,
            };
            if source.observation_id == 0
                || source.frame.len() > crate::desktop::FRAME_HISTORY_BYTES
                || !self.overlay.is_visible_surface()
            {
                return None;
            }
            scene.shapes.clear();
            context.notice = Some(StillExportSaving);
            self.wait(self.overlay.present_hud(scene.clone(), context.clone()))
                .await
                .ok()?;
            let cancel = self.ctx.cancellation_token.clone();
            let pixels = source.frame.clone();
            let staged = tokio::task::spawn_blocking(move || {
                let mut png = std::io::Cursor::new(Vec::new());
                pixels.write_to(&mut png, image::ImageFormat::Png).ok()?;
                crate::screenshots::stage_png(&settings, png.get_ref(), &cancel).ok()
            })
            .await
            .ok()??;
            // Poll any queued cancellation before allowing publication.
            tokio::task::yield_now().await;
            if self.ctx.cancellation_token.is_cancelled()
                || Instant::now() >= self.ctx.deadline
                || !self.overlay.is_visible_surface()
            {
                return None;
            }
            self.preflight(&source, None).await.ok()?;
            tokio::task::spawn_blocking(move || staged.commit())
                .await
                .ok()?
                .ok()?;
            self.attempt
                .as_ref()?
                .mark(source.observation_id, DispatchDisposition::Dispatched);
            Some(source.observation_id)
        }
        .await;
        if !self.ctx.cancellation_token.is_cancelled() {
            context.notice = Some(if save.is_some() {
                StillExportSaved
            } else {
                StillExportFailed
            });
            let _ = self.wait(self.overlay.present_hud(scene, context)).await;
        }
        save.map_or_else(
            || ResultMsg::Failed(STILL_EXPORT_UNAVAILABLE.into()),
            |observation_id| ResultMsg::StillExported { observation_id },
        )
    }

    pub async fn execute(
        &mut self,
        update: Update,
        instant: bool,
        pin: Option<&ResolvedAction>,
        before_out: Option<&mut Observation>,
    ) -> Result<ResultMsg, ControlError> {
        telemetry::scope_motion(self.execute_inner(update, instant, pin, before_out)).await
    }

    async fn before_native(
        &self,
        frame: &Observation,
        destination: Option<&str>,
        focus: Option<&str>,
    ) -> Result<(), ControlError> {
        let a = self.attempt.as_ref().unwrap();
        if a.bound.get().is_none()
            && let Some(query) = focus
        {
            // A focus lookup can refresh its baseline while enumerating windows.
            self.evaluate(
                frame,
                &ResolvedAction {
                    observation_id: frame.observation_id,
                    bounds: frame.bounds,
                    step: ResolvedStep::FocusWindow(query.into()),
                },
            )
            .await?;
        }
        if self.binding.kind != SurfaceKind::Native
            || a.bound
                .get()
                .and_then(|b| b.request().destination.as_ref())
                .is_some_and(|w| Some(w.id.as_str()) != destination)
        {
            return Err(a.refuse(RefusalCode::StaleTarget));
        }
        self.preflight(frame, None).await?;
        a.mark(frame.observation_id, DispatchDisposition::Uncertain);
        Ok(())
    }

    async fn execute_inner(
        &mut self,
        update: Update,
        instant: bool,
        pin: Option<&ResolvedAction>,
        before_out: Option<&mut Observation>,
    ) -> Result<ResultMsg, ControlError> {
        if self.ctx.cancellation_token.is_cancelled() {
            return Err(ModelError::Cancelled.into());
        }
        if let Update::Ready(Action::Wait(delay)) = update {
            let started_at = Instant::now();
            let until = started_at
                .checked_add(delay)
                .ok_or_else(|| ControlError::InvalidRequest("Invalid wait".into()))?;
            self.wait(async {
                tokio::time::sleep_until(until).await;
                Ok::<_, ModelError>(())
            })
            .await?;
            let observation_id = self
                .last
                .as_ref()
                .map(|o| o.observation_id)
                .unwrap_or_default();
            return Ok(executed(
                Receipt {
                    observation_id,
                    started_at,
                    completed_at: Instant::now(),
                },
                None,
            ));
        }
        if matches!(
            update,
            Update::Ready(Action::Inspect {
                target: Some(Target::Node(_))
            })
        ) {
            let frame = self.capture(self.capture_request.clone()).await?;
            if let Err(code) = self.check_nodes(&update, &frame).await {
                return Ok(ResultMsg::Failed(code.label().into()));
            }
        }
        if matches!(update, Update::Ready(Action::Inspect { target: None })) {
            let started_at = Instant::now();
            let observation_id = self
                .capture(self.capture_request.clone())
                .await?
                .observation_id;
            return Ok(executed(
                Receipt {
                    observation_id,
                    started_at,
                    completed_at: Instant::now(),
                },
                None,
            ));
        }
        match gate::effect(&update) {
            gate::Effect::ReadOnly => {}
            gate::Effect::ExternalInput => {
                // The native worker has no external dispatch path.
                return Ok(ResultMsg::Failed("adapter_unavailable".into()));
            }
            gate::Effect::StillExport => {
                return Ok(ResultMsg::Failed(STILL_EXPORT_UNAVAILABLE.into()));
            }
            gate::Effect::DesktopInput => {
                let permitted = if pin.is_some() {
                    ExecutionMode::StepConfirm
                } else {
                    ExecutionMode::Standard
                };
                if self.ctx.execution_mode.is_stricter_than(permitted) {
                    return Ok(ResultMsg::Failed(
                        "Desktop input not authorized in this mode".into(),
                    ));
                }
            }
        }
        let mut before = if instant
            && let Update::Ready(Action::Key { ref chord }) = update
            && instant::is_browser_recheck_chord(chord)
        {
            let fresh = if pin.is_some() {
                self.before().await?
            } else {
                self.capture(self.capture_request.clone()).await?
            };
            if !instant::is_browser(fresh.active_window.as_ref()) {
                return Ok(ResultMsg::Failed(
                    "Focused window is no longer a browser".into(),
                ));
            }
            fresh
        } else {
            self.before().await?
        };
        let mut id = before.observation_id;
        let started_at = Instant::now();
        let mut predicate = None;
        let mut resolved_window_id: Option<String> = None;
        let mut grounded = false;
        let mut effect = String::new();
        let mut grounding_method = telemetry::GroundingMethod::Point;
        let mut target_summary = String::new();
        let mut target_sensitive = false;
        let (receipt, target_roi) = match update {
            Update::SemanticAction {
                intent,
                target,
                expected_effect,
            } => {
                effect = expected_effect;
                match canonical_semantic_intent(&intent, &target).as_str() {
                    "clipboard_paste" => {
                        target_sensitive = true;
                        target_summary = "clipboard_paste".into();
                        let primitive = if target.is_empty() {
                            Primitive::Key {
                                chord: self.desktop.paste_chord(),
                            }
                        } else {
                            Primitive::Text(target)
                        };
                        (self.apply(&before, primitive).await?, None)
                    }
                    "focus_window" => {
                        native::validate_focus_target(&target)?;
                        if let Some(candidates) = self.wait(self.desktop.list_windows()).await? {
                            match pick_focus_window(&candidates, &target) {
                                FocusMatch::Unique(chosen) => {
                                    if let Some(confirmed) = self
                                        .confirm_already_focused(
                                            &mut before,
                                            before_out,
                                            started_at,
                                            |obs| {
                                                obs.active_window.as_ref().is_some_and(|active| {
                                                    active.id.eq_ignore_ascii_case(&chosen.id)
                                                })
                                            },
                                        )
                                        .await?
                                    {
                                        return Ok(confirmed);
                                    }
                                    id = before.observation_id;
                                    self.before_native(&before, Some(&chosen.id), Some(&target))
                                        .await?;
                                    let activated = self
                                        .wait(self.desktop.focus_window_by_id(&chosen.id))
                                        .await?;
                                    // A unique ID or app can still have a shared title.
                                    // Never retry by title if it loses that distinction.
                                    if !activated
                                        && matches!(
                                            pick_focus_window(&candidates, &chosen.title),
                                            FocusMatch::Unique(window) if window.id == chosen.id
                                        )
                                    {
                                        // The exact-ID check below reports the real
                                        // outcome, so a fallback that exits non-zero
                                        // (AppActivate sometimes does after it has
                                        // focused the window) must not end the step.
                                        // Cancellation and deadline errors still do.
                                        self.before_native(
                                            &before,
                                            Some(&chosen.id),
                                            Some(&target),
                                        )
                                        .await?;
                                        match self
                                            .wait(native::launch("focus_window", &chosen.title))
                                            .await
                                        {
                                            Ok(())
                                            | Err(ControlError::Desktop(DesktopError::Backend(
                                                _,
                                            ))) => {}
                                            Err(error) => return Err(error),
                                        }
                                    }
                                    resolved_window_id = Some(chosen.id.clone());
                                }
                                FocusMatch::Ambiguous(matches) => {
                                    return Ok(ResultMsg::Failed(
                                        crate::desktop::focus::format_ambiguous(&target, &matches),
                                    ));
                                }
                                FocusMatch::None => {
                                    return Err(DesktopError::Backend(format!(
                                        "focus_window failed: no window matches \"{target}\""
                                    ))
                                    .into());
                                }
                            }
                        } else {
                            if let Some(confirmed) = self
                                .confirm_already_focused(
                                    &mut before,
                                    before_out,
                                    started_at,
                                    |obs| native::focused(obs, &target),
                                )
                                .await?
                            {
                                return Ok(confirmed);
                            }
                            id = before.observation_id;
                            self.before_native(&before, None, Some(&target)).await?;
                            self.wait(native::launch("focus_window", &target)).await?;
                            predicate = Some(OsPredicate::WindowTitleContains(target));
                        }
                        self.attempt
                            .as_ref()
                            .unwrap()
                            .mark(id, DispatchDisposition::Dispatched);
                        let receipt = Receipt {
                            observation_id: id,
                            started_at,
                            completed_at: Instant::now(),
                        };
                        (receipt, None)
                    }
                    name @ ("open_url" | "launch_app" | "minimize_window" | "close_window") => {
                        let resolved_target = match name {
                            #[cfg(target_os = "linux")]
                            "launch_app" if native::validate_target(name, &target).is_ok() => {
                                let pin = pin.or_else(|| self.attempt.as_ref()?.resolved.get());
                                match pin.map(|p| &p.step) {
                                    Some(ResolvedStep::LaunchApp(id)) => id,
                                    _ => &self.wait(resolve_launch_target(target.clone())).await?,
                                }
                            }
                            _ => &target,
                        };
                        self.before_native(&before, None, None).await?;
                        let dispatch = native::dispatch(self, name, resolved_target).await?;
                        self.attempt.as_ref().unwrap().mark(id, dispatch);
                        if dispatch != DispatchDisposition::Dispatched {
                            return Ok(ResultMsg::Failed(format!("Native dispatch: {dispatch:?}")));
                        }
                        let receipt = Receipt {
                            observation_id: id,
                            started_at,
                            completed_at: Instant::now(),
                        };
                        let win32 = cfg!(windows)
                            || self.desktop.capabilities().intervention.is_some_and(|cap| {
                                cap.source == InterventionSource::Win32LowLevelHook
                            });
                        if name == "launch_app" && win32 {
                            let result = native::reconcile_foreground(self, &target, receipt).await;
                            return Ok(match result {
                                Ok(evidence) => ResultMsg::Verified(evidence),
                                Err(error) => ResultMsg::AppliedUnverified {
                                    receipt,
                                    reason: format!(
                                        "Launch dispatched. Foreground unverified: {error}"
                                    ),
                                },
                            });
                        }
                        (receipt, None)
                    }
                    name if name == "click" || gate::destructive(name) => {
                        let query = if target.trim().is_empty() {
                            intent
                        } else {
                            target
                        };
                        grounding_method = telemetry::GroundingMethod::Query;
                        target_summary = query.clone();
                        let mut resolved_target = Target::Query(query.clone());
                        if pin.is_none() {
                            let ocr_engine = self
                                .desktop
                                .capabilities()
                                .intervention
                                .is_some_and(|i| i.source != InterventionSource::Fake)
                                .then(|| crate::desktop::semantic::ocr::try_platform_ocr().ok())
                                .flatten();
                            let mut cache = crate::desktop::semantic::ElementCache::new();
                            match self.resolve_query_with_fallbacks(
                                &mut cache,
                                &before,
                                &query,
                                before.bounds,
                                ocr_engine.as_deref(),
                            ) {
                                Ok(Some((center, _bounds, method))) => {
                                    grounding_method = method;
                                    resolved_target = Target::Point(center);
                                }
                                Ok(None) => {}
                                Err(code) => return Ok(ResultMsg::Failed(code.label().into())),
                            }
                        }
                        let goal = motion::goal(Action::Click {
                            target: resolved_target,
                            button: MouseButton::Left,
                            count: 1,
                        })?;
                        grounded = true;
                        self.drive_fresh(&mut before, goal, pin).await?
                    }
                    _ => return Ok(ResultMsg::Failed("Unsupported semantic action".into())),
                }
            }
            Update::Ready(Action::Key { chord }) => {
                (self.apply(&before, Primitive::Key { chord }).await?, None)
            }
            Update::Ready(Action::Text(text)) => {
                (self.apply(&before, Primitive::Text(text)).await?, None)
            }
            Update::Ready(Action::Scroll {
                target: Target::Point(target),
                delta,
            }) if instant && pin.is_none() => (
                self.apply(&before, Primitive::Scroll { target, delta })
                    .await?,
                None,
            ),
            Update::Ready(action) => {
                let mut action = action;
                match &action {
                    Action::Click { target, .. }
                    | Action::Move { target }
                    | Action::Scroll { target, .. } => match target {
                        Target::Point(p) => {
                            grounding_method = telemetry::GroundingMethod::Point;
                            target_summary = format!("{:.3},{:.3}", p.x, p.y);
                        }
                        Target::Node(node_id) => {
                            grounding_method = telemetry::GroundingMethod::Node;
                            target_summary = format!("node:{node_id}");
                        }
                        Target::Query(q) => {
                            grounding_method = telemetry::GroundingMethod::Query;
                            target_summary = q.clone();
                        }
                    },
                    _ => {}
                }
                if pin.is_none()
                    && let Action::Click {
                        target: Target::Query(q),
                        button,
                        count,
                    } = &action
                {
                    let ocr_engine = self
                        .desktop
                        .capabilities()
                        .intervention
                        .is_some_and(|i| i.source != InterventionSource::Fake)
                        .then(|| crate::desktop::semantic::ocr::try_platform_ocr().ok())
                        .flatten();
                    let mut cache = crate::desktop::semantic::ElementCache::new();
                    match self.resolve_query_with_fallbacks(
                        &mut cache,
                        &before,
                        q,
                        before.bounds,
                        ocr_engine.as_deref(),
                    ) {
                        Ok(Some((center, _bounds, method))) => {
                            grounding_method = method;
                            action = Action::Click {
                                target: Target::Point(center),
                                button: *button,
                                count: *count,
                            };
                        }
                        Ok(None) => {}
                        Err(code) => return Ok(ResultMsg::Failed(code.label().into())),
                    }
                }
                effect = match &action {
                    Action::Click { .. } => "The requested target was clicked.",
                    Action::Drag { .. } => "The item moved to its destination.",
                    Action::Scroll { .. } => "The target scrolled.",
                    _ => "",
                }
                .into();
                grounded = true;
                self.drive_fresh(&mut before, motion::goal(action)?, pin)
                    .await?
            }
            Update::Block(_) => {
                return Ok(ResultMsg::Failed(
                    "Action block execution pending scheduler integration".into(),
                ));
            }
            _ => return Ok(ResultMsg::Failed("Unsupported action".into())),
        };
        if instant || effect.is_empty() || self.post_action == PostAction::ClientManaged {
            let grounding =
                grounded.then(|| receipt.started_at.saturating_duration_since(started_at));
            return Ok(executed(receipt, grounding));
        }
        let mut after = match self.after(receipt).await {
            Ok(frame) => frame,
            Err(failure) => {
                telemetry::record_pointer_accuracy(telemetry::PointerAccuracyRecord::new(
                    grounding_method,
                    &target_summary,
                    target_sensitive,
                    target_roi,
                    Some(receipt.observation_id),
                    telemetry::TargetHitOutcome::Unverified,
                    None,
                ));
                return Ok(failure);
            }
        };
        // Real desktop apps often take 50-250 ms to repaint after a click; if the first
        // post-action frame (~24 ms) shows no change in the target ROI, wait briefly and
        // re-capture before passing the frames to verification (FakeDesktop tests stay instant).
        if let Some(roi) = target_roi
            && resolved_window_id.is_none()
            && predicate.is_none()
            && self
                .desktop
                .capabilities()
                .intervention
                .is_some_and(|i| i.source != InterventionSource::Fake)
        {
            let cancellation = self.ctx.cancellation_token.clone();
            let settle = RepaintSettle {
                cancellation: &cancellation,
                deadline: self.ctx.deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            };
            after = settle_repaint(&before, after, roi, settle, self, |work| {
                Box::pin(work.after(receipt))
            })
            .await;
        }
        let observation_id = after.observation_id;
        let check = Check {
            target_roi,
            before,
            after,
            expected_effect: effect,
            predicate,
            stop_condition: None,
        };
        let event_confirmed = execution::verify_with_optional_event::<std::future::Pending<bool>>(
            Duration::ZERO,
            None,
        )
        .await;
        let verdict = if event_confirmed {
            Verdict::Confirmed {
                reason: "Confirmed by event".into(),
            }
        } else if let Some(expected_id) = resolved_window_id.as_deref() {
            native::verify_focused_window_id(&check.after, expected_id)
        } else if let Some(OsPredicate::WindowTitleContains(target)) = &check.predicate
            && native::focused(&check.after, target)
        {
            Verdict::Confirmed {
                reason: "Window focused".into(),
            }
        } else {
            match self.wait(self.verify.assess(self.ctx.clone(), check)).await {
                Ok(verdict) => verdict,
                Err(error) => {
                    telemetry::record_pointer_accuracy(telemetry::PointerAccuracyRecord::new(
                        grounding_method,
                        &target_summary,
                        target_sensitive,
                        target_roi,
                        Some(receipt.observation_id),
                        telemetry::TargetHitOutcome::Unverified,
                        None,
                    ));
                    return Ok(ResultMsg::AppliedUnverified {
                        receipt,
                        reason: format!("Action executed. Verification failed: {error}"),
                    });
                }
            }
        };
        if grounded {
            let outcome = match &verdict {
                Verdict::Confirmed { .. } => telemetry::TargetHitOutcome::Hit,
                Verdict::Uncertain { .. } => telemetry::TargetHitOutcome::Unverified,
                _ => telemetry::TargetHitOutcome::Missed,
            };
            let pixel_error_px = self.last_click.lock().ok().and_then(|slot| {
                let meta = slot.as_ref()?;
                let roi = target_roi?;
                Some(telemetry::bounds_pixel_error(roi, meta.screen_point))
            });
            telemetry::record_pointer_accuracy(telemetry::PointerAccuracyRecord::new(
                grounding_method,
                &target_summary,
                target_sensitive,
                target_roi,
                Some(observation_id),
                outcome,
                pixel_error_px,
            ));
        }
        Ok(ResultMsg::Verified(Evidence {
            observation_id,
            verdict,
            elapsed: started_at.elapsed(),
        }))
    }
}

pub(super) fn executed(receipt: Receipt, grounding: Option<Duration>) -> ResultMsg {
    ResultMsg::Executed {
        timings: Timings {
            queued: Duration::ZERO,
            grounding,
            execution: receipt.completed_at.duration_since(receipt.started_at),
        },
        receipt,
    }
}

const REPAINT_SETTLE_RETRIES: usize = 2;
const REPAINT_SETTLE_DELAY: Duration = Duration::from_millis(150);

/// Re-capture after a real-desktop action when the first post-action frame is
/// unchanged inside the target ROI. The loop is bounded, stops immediately on
/// cancellation or deadline expiry, and never alters a changed/inconclusive
/// first frame. Any recapture failure keeps the last good frame for verification
/// rather than turning an executed action into an automatic success.
struct RepaintSettle<'a> {
    cancellation: &'a CancellationToken,
    deadline: Instant,
    retries: usize,
    delay: Duration,
}

async fn settle_repaint<C, F>(
    before: &Observation,
    mut after: Observation,
    roi: Rect,
    settle: RepaintSettle<'_>,
    context: &mut C,
    mut recapture: F,
) -> Observation
where
    F: for<'a> FnMut(&'a mut C) -> BoxFuture<'a, Result<Observation, ResultMsg>>,
{
    let gate = crate::frame::FrameGate::default();
    for _ in 0..settle.retries {
        if settle.cancellation.is_cancelled()
            || Instant::now() >= settle.deadline
            || gate.compare_roi(before, &after, roi) != crate::frame::RoiComparison::Unchanged
        {
            break;
        }
        let wake = (Instant::now() + settle.delay).min(settle.deadline);
        tokio::select! {
            biased;
            _ = settle.cancellation.cancelled() => break,
            _ = tokio::time::sleep_until(wake) => {}
        }
        if settle.cancellation.is_cancelled() || Instant::now() >= settle.deadline {
            break;
        }
        match recapture(context).await {
            Ok(frame) => after = frame,
            Err(_) => break,
        }
    }
    after
}

/// Normalize natural model-emitted semantic launch phrasing (e.g.
/// `"Launch Google Chrome"` with target `"Google Chrome"`) to `"launch_app"`.
fn canonical_semantic_intent(intent: &str, target: &str) -> String {
    let lower = intent.trim().to_ascii_lowercase();
    if lower.starts_with("launch ")
        && !target.trim().is_empty()
        && !target.trim().starts_with("http://")
        && !target.trim().starts_with("https://")
    {
        return "launch_app".into();
    }
    lower
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Arc;

    use futures::future::BoxFuture;
    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::desktop::Observation;
    use crate::frame::{FrameGate, RoiComparison};

    const ROI: Rect = Rect {
        x: 50,
        y: 40,
        width: 80,
        height: 60,
    };

    fn observation(id: u64, frame: RgbaImage) -> Observation {
        Observation {
            observation_id: id,
            captured_at: Instant::now(),
            bounds: Rect {
                x: 0,
                y: 0,
                width: 200,
                height: 150,
            },
            frame: Arc::new(frame),
            monitors: vec![],
            active_window: None,
            pointer: None,
        }
    }

    fn unchanged_frame() -> RgbaImage {
        RgbaImage::from_pixel(200, 150, Rgba([20, 20, 20, 255]))
    }

    fn changed_frame() -> RgbaImage {
        let mut frame = unchanged_frame();
        for y in 50..70 {
            for x in 60..80 {
                frame.put_pixel(x, y, Rgba([230, 230, 230, 255]));
            }
        }
        frame
    }

    struct Script {
        frames: VecDeque<Result<Observation, ResultMsg>>,
        calls: usize,
    }

    impl Script {
        fn new(frames: impl IntoIterator<Item = Result<Observation, ResultMsg>>) -> Self {
            Self {
                frames: frames.into_iter().collect(),
                calls: 0,
            }
        }
    }

    fn recapture(script: &mut Script) -> BoxFuture<'_, Result<Observation, ResultMsg>> {
        script.calls += 1;
        let next = script
            .frames
            .pop_front()
            .unwrap_or_else(|| Err(ResultMsg::Failed("unexpected recapture".into())));
        Box::pin(async move { next })
    }

    #[tokio::test(start_paused = true)]
    async fn repaint_retry_returns_a_changed_second_frame() {
        let before = observation(1, unchanged_frame());
        let first_after = observation(2, unchanged_frame());
        let changed = observation(3, changed_frame());
        let token = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut script = Script::new([Ok(changed.clone())]);
        let result = settle_repaint(
            &before,
            first_after,
            ROI,
            RepaintSettle {
                cancellation: &token,
                deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            },
            &mut script,
            recapture,
        )
        .await;
        assert_eq!(script.calls, 1);
        assert_eq!(result.observation_id, changed.observation_id);
        assert_eq!(
            FrameGate::default().compare_roi(&before, &result, ROI),
            RoiComparison::MeaningfulChange
        );
    }

    #[tokio::test(start_paused = true)]
    async fn repaint_retry_is_bounded_to_two_recaptures() {
        let before = observation(1, unchanged_frame());
        let first_after = observation(2, unchanged_frame());
        let retried = observation(3, unchanged_frame());
        let last = observation(4, unchanged_frame());
        let token = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut script = Script::new([Ok(retried), Ok(last.clone())]);
        let result = settle_repaint(
            &before,
            first_after,
            ROI,
            RepaintSettle {
                cancellation: &token,
                deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            },
            &mut script,
            recapture,
        )
        .await;
        assert_eq!(
            script.calls, 2,
            "only the two bounded retries may recapture"
        );
        assert_eq!(result.observation_id, last.observation_id);
        assert_eq!(
            FrameGate::default().compare_roi(&before, &result, ROI),
            RoiComparison::Unchanged
        );
    }

    #[tokio::test(start_paused = true)]
    async fn changed_first_frame_is_not_recaptured() {
        let before = observation(1, unchanged_frame());
        let first_after = observation(2, changed_frame());
        let token = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let started = Instant::now();
        let mut script = Script::new([]);
        let result = settle_repaint(
            &before,
            first_after.clone(),
            ROI,
            RepaintSettle {
                cancellation: &token,
                deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            },
            &mut script,
            recapture,
        )
        .await;
        assert_eq!(script.calls, 0);
        assert_eq!(result.observation_id, first_after.observation_id);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn retry_stops_before_waiting_when_already_cancelled() {
        let before = observation(1, unchanged_frame());
        let first_after = observation(2, unchanged_frame());
        let token = CancellationToken::new();
        token.cancel();
        let deadline = Instant::now() + Duration::from_secs(5);
        let started = Instant::now();
        let mut script = Script::new([]);
        let result = settle_repaint(
            &before,
            first_after.clone(),
            ROI,
            RepaintSettle {
                cancellation: &token,
                deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            },
            &mut script,
            recapture,
        )
        .await;
        assert_eq!(script.calls, 0);
        assert_eq!(result.observation_id, first_after.observation_id);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn retry_stops_mid_wait_when_cancelled() {
        let before = observation(1, unchanged_frame());
        let first_after = observation(2, unchanged_frame());
        let token = CancellationToken::new();
        let cancel = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let started = Instant::now();
        let mut script = Script::new([]);
        let result = settle_repaint(
            &before,
            first_after.clone(),
            ROI,
            RepaintSettle {
                cancellation: &token,
                deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            },
            &mut script,
            recapture,
        )
        .await;
        assert_eq!(script.calls, 0);
        assert_eq!(result.observation_id, first_after.observation_id);
        assert_eq!(started.elapsed(), Duration::from_millis(50));
    }

    #[tokio::test(start_paused = true)]
    async fn retry_stops_at_the_deadline_instead_of_waiting_the_full_delay() {
        let before = observation(1, unchanged_frame());
        let first_after = observation(2, unchanged_frame());
        let token = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_millis(40);
        let started = Instant::now();
        let mut script = Script::new([]);
        let result = settle_repaint(
            &before,
            first_after.clone(),
            ROI,
            RepaintSettle {
                cancellation: &token,
                deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            },
            &mut script,
            recapture,
        )
        .await;
        assert_eq!(script.calls, 0);
        assert_eq!(result.observation_id, first_after.observation_id);
        assert_eq!(started.elapsed(), Duration::from_millis(40));
        assert!(started.elapsed() < REPAINT_SETTLE_DELAY);
    }

    #[tokio::test(start_paused = true)]
    async fn recapture_failure_keeps_the_last_frame() {
        let before = observation(1, unchanged_frame());
        let first_after = observation(2, unchanged_frame());
        let token = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut script = Script::new([Err(ResultMsg::AppliedUnverified {
            receipt: Receipt {
                observation_id: 1,
                started_at: Instant::now(),
                completed_at: Instant::now(),
            },
            reason: "capture failed".into(),
        })]);
        let result = settle_repaint(
            &before,
            first_after.clone(),
            ROI,
            RepaintSettle {
                cancellation: &token,
                deadline,
                retries: REPAINT_SETTLE_RETRIES,
                delay: REPAINT_SETTLE_DELAY,
            },
            &mut script,
            recapture,
        )
        .await;
        assert_eq!(script.calls, 1);
        assert_eq!(result.observation_id, first_after.observation_id);
    }

    #[tokio::test]
    async fn resolve_node_and_query_use_element_cache_and_ocr_fallback() {
        use crate::desktop::{
            FakeDesktop, SemanticSnapshot, WindowIdentity,
            semantic::{ElementCache, FakeOcr, OcrError, SemanticCacheKey, SemanticNode},
        };

        let desktop = FakeDesktop::new();
        let frame = desktop.observe(CaptureRequest::default()).await.unwrap();
        let surface = desktop.binding().reference;
        let window = WindowIdentity {
            id: "1".into(),
            app: Some("Fake".into()),
            process_id: Some(42),
            lifetime: None,
        };
        let sample = SemanticSnapshot {
            binding: surface,
            sampled_mono_us: 10,
            topology_revision: 1,
            window: window.clone(),
            nodes: vec![
                SemanticNode {
                    id: 7,
                    parent: None,
                    role: "button".into(),
                    protected: false,
                    name: Some("Save".into()),
                    bounds: Some(Rect {
                        x: 100,
                        y: 100,
                        width: 80,
                        height: 40,
                    }),
                },
                SemanticNode {
                    id: 8,
                    parent: None,
                    role: "edit".into(),
                    protected: true,
                    name: None,
                    bounds: Some(Rect {
                        x: 200,
                        y: 100,
                        width: 120,
                        height: 30,
                    }),
                },
            ],
            truncated: false,
        };
        let key = SemanticCacheKey::from_parts(frame.observation_id, surface, &window, 1, 1);

        let mut cache = ElementCache::new();
        // Node cache hit and protected refusal.
        let (pt, bounds) = resolve_node_in_cache(
            &mut cache,
            key.clone(),
            surface,
            1,
            &sample,
            7,
            frame.bounds,
        )
        .unwrap();
        assert_eq!(bounds.x, 100);
        assert!(pt.x > 0.0 && pt.y > 0.0);
        assert_eq!(
            resolve_node_in_cache(
                &mut cache,
                key.clone(),
                surface,
                1,
                &sample,
                8,
                frame.bounds
            ),
            Err(RefusalCode::ProtectedEntry)
        );

        // Query hit via ElementCache.
        let cached = resolve_query_in_cache_or_ocr(
            &mut cache,
            Some(key.clone()),
            surface,
            1,
            Some(&sample),
            &frame,
            "save",
            frame.bounds,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(cached.2, telemetry::GroundingMethod::Query);

        // Stale topology revision in cache is invalidated and refused.
        let mut stale_cache = ElementCache::new();
        stale_cache.store_bound(
            SemanticCacheKey::from_parts(frame.observation_id, surface, &window, 99, 99),
            Vec::new(),
        );
        assert_eq!(
            resolve_node_in_cache(&mut stale_cache, key, surface, 1, &sample, 7, frame.bounds),
            Err(RefusalCode::StaleContext)
        );

        // OCR fallback works when semantic cache misses and returns GroundingMethod::Ocr.
        let ocr = FakeOcr::with_lines(vec![FakeOcr::line("Submit", 10, 20, 100, 40)]);
        let mut empty_cache = ElementCache::new();
        let ocr_hit = resolve_query_in_cache_or_ocr(
            &mut empty_cache,
            None,
            surface,
            1,
            None,
            &frame,
            "submit",
            frame.bounds,
            Some(&ocr),
        )
        .unwrap()
        .unwrap();
        assert_eq!(ocr_hit.2, telemetry::GroundingMethod::Ocr);

        // Empty or failing OCR cleanly falls back to None without panicking.
        let failing = FakeOcr::failing(OcrError::LanguageUnavailable("en-US".into()));
        assert_eq!(
            resolve_query_in_cache_or_ocr(
                &mut empty_cache,
                None,
                surface,
                1,
                None,
                &frame,
                "submit",
                frame.bounds,
                Some(&failing),
            ),
            Ok(None)
        );
    }

    #[test]
    fn canonical_semantic_intent_normalizes_model_launch_phrasing() {
        assert_eq!(
            canonical_semantic_intent("Launch Google Chrome", "Google Chrome"),
            "launch_app"
        );
        assert_eq!(
            canonical_semantic_intent("launch_app", "chrome"),
            "launch_app"
        );
        assert_eq!(
            canonical_semantic_intent("launch url", "https://example.com"),
            "launch url"
        );
        assert_eq!(
            canonical_semantic_intent("open_url", "https://example.com"),
            "open_url"
        );
    }
}
