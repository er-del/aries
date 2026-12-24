//! 4-tier action resolver: Direct -> Saved UIA selector -> Saved position -> Model.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures::{StreamExt, future::BoxFuture, stream};
use image::RgbaImage;

use crate::{
    desktop::{
        Rect,
        semantic::uia::{SelectorMatch, UiaSelector},
    },
    grammar::{CommandKind, CoordinateSpace, LineParser, Parsed, StreamGuard},
    instant::{self, Intent, LastScroll, MouseClickButton},
    memory::store::{
        AnchorCorner, MemoryError, PATCH_MAD_THRESHOLD, PATCH_SIZE, PatchSignature,
        RelativePosition, ResolutionRecord, ResolutionStep, SavedActionKind, UiMemoryStore,
        UiTheme, normalize_app, normalize_phrase, now_unix_ms,
    },
    models::{Brain, BrainEvent, BrainInput, Ctx},
};

/// Live window metadata required to resolve saved UI memory safely.
#[derive(Clone, Debug)]
pub struct WindowContext {
    pub app: String,
    pub window_id: String,
    pub window_class: Option<String>,
    pub bounds: Rect,
    pub app_version: String,
    pub dpi: u32,
    pub theme: UiTheme,
    pub pointer: Option<(i32, i32)>,
}

/// Candidate action produced by the Model step (Tier 4).
#[derive(Clone, Debug)]
pub struct ModelProposal {
    pub action: SavedActionKind,
    pub target_point: Option<(i32, i32)>,
    pub selector: Option<UiaSelector>,
    pub is_password: bool,
}

/// Result of executing and verifying an action through the desktop backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecOutcome {
    pub verified: bool,
    pub target_is_password: bool,
    pub detail: String,
}

/// Platform/fake desktop abstraction used by the 4-tier resolver.
pub trait MemoryBackend: Send + Sync {
    fn execute_intent<'a>(
        &'a self,
        intent: &'a Intent,
        ctx: &'a WindowContext,
    ) -> BoxFuture<'a, Result<ExecOutcome, String>>;

    fn find_selector<'a>(
        &'a self,
        selector: &'a UiaSelector,
        ctx: &'a WindowContext,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<Option<SelectorMatch>, String>>;

    fn capture_frame<'a>(
        &'a self,
        ctx: &'a WindowContext,
    ) -> BoxFuture<'a, Result<RgbaImage, String>>;

    fn execute_at<'a>(
        &'a self,
        action: &'a SavedActionKind,
        point: Option<(i32, i32)>,
        ctx: &'a WindowContext,
    ) -> BoxFuture<'a, Result<ExecOutcome, String>>;
}

/// Model lookup abstraction for Tier 4 (backed by DeskDive's `Brain` adapter in production).
pub trait ModelLookup: Send + Sync {
    fn locate<'a>(
        &'a self,
        phrase: &'a str,
        ctx: &'a WindowContext,
        frame: Option<&'a RgbaImage>,
    ) -> BoxFuture<'a, Result<Option<ModelProposal>, String>>;
}

/// Adapter connecting the Tier-4 model step to DeskDive's existing `Brain` provider contract.
pub struct BrainModelLookup {
    brain: Arc<dyn Brain>,
    ctx: Ctx,
    space: CoordinateSpace,
}

impl BrainModelLookup {
    pub fn new(brain: Arc<dyn Brain>, ctx: Ctx, space: CoordinateSpace) -> Self {
        Self { brain, ctx, space }
    }
}

impl ModelLookup for BrainModelLookup {
    fn locate<'a>(
        &'a self,
        phrase: &'a str,
        ctx: &'a WindowContext,
        _frame: Option<&'a RgbaImage>,
    ) -> BoxFuture<'a, Result<Option<ModelProposal>, String>> {
        let prompt = format!(
            "App: {}. Window bounds: {}x{} at ({}, {}). Respond with one command line for: {phrase}",
            ctx.app, ctx.bounds.width, ctx.bounds.height, ctx.bounds.x, ctx.bounds.y
        );
        Box::pin(async move {
            let mut events = self.brain.open(
                self.ctx.clone(),
                stream::iter([BrainInput::Text(prompt)]).boxed(),
            );
            let mut guard = StreamGuard::new();
            let mut parser = LineParser::new(
                Some(ctx.bounds.width),
                Some(ctx.bounds.height),
                self.space,
            );
            while let Some(event) = events.next().await {
                let event = event.map_err(|e| e.to_string())?;
                if let BrainEvent::TextDelta(chunk) = event {
                    let clean = guard.feed_plain(&chunk);
                    for parsed in parser.feed(&clean, None) {
                        if let Some(proposal) = command_to_proposal(parsed) {
                            return Ok(Some(proposal));
                        }
                    }
                }
            }
            for parsed in parser.flush(None) {
                if let Some(proposal) = command_to_proposal(parsed) {
                    return Ok(Some(proposal));
                }
            }
            Ok(None)
        })
    }
}

fn command_to_proposal(parsed: Parsed) -> Option<ModelProposal> {
    let Parsed::Command(cmd) = parsed else {
        return None;
    };
    let (action, target_point) = match cmd.kind {
        CommandKind::Click {
            x,
            y,
            button,
            count,
        } => (SavedActionKind::Click { button, count }, Some((x, y))),
        CommandKind::Double { x, y } => (
            SavedActionKind::Click {
                button: "left".into(),
                count: 2,
            },
            Some((x, y)),
        ),
        CommandKind::Type { text } => (SavedActionKind::Type { text }, None),
        CommandKind::Press { keys } => (SavedActionKind::Key { keys }, None),
        CommandKind::Open { target } => (SavedActionKind::Open { target }, None),
        CommandKind::Minimize => (SavedActionKind::Minimize, None),
        CommandKind::Close => (SavedActionKind::Close, None),
        _ => return None,
    };
    Some(ModelProposal {
        action,
        target_point,
        selector: None,
        is_password: false,
    })
}

/// Summary returned after resolving and executing a single user request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolutionResult {
    pub record: ResolutionRecord,
    pub saved: bool,
    pub error: Option<String>,
}

/// Runs the 4-tier lookup pipeline and persists verified entries & audit logs.
pub struct FourTierResolver {
    store: UiMemoryStore,
    uia_timeout: Duration,
    last_scroll: std::sync::Mutex<Option<LastScroll>>,
}

impl FourTierResolver {
    pub fn new(store: UiMemoryStore) -> Self {
        Self {
            store,
            uia_timeout: Duration::from_millis(250),
            last_scroll: std::sync::Mutex::new(None),
        }
    }

    pub fn with_uia_timeout(mut self, timeout: Duration) -> Self {
        self.uia_timeout = timeout;
        self
    }

    pub fn store(&self) -> &UiMemoryStore {
        &self.store
    }

    pub async fn resolve_and_execute(
        &self,
        phrase: &str,
        ctx: &WindowContext,
        backend: &dyn MemoryBackend,
        model: &dyn ModelLookup,
    ) -> Result<ResolutionResult, MemoryError> {
        let started = Instant::now();
        let norm_phrase = normalize_phrase(phrase);
        let norm_app = normalize_app(&ctx.app);
        let mut model_calls = 0u32;
        let mut discarded_stale = false;

        // Tier 1: Direct API / keyboard shortcut / instant command grammar.
        let last_scroll = *self.last_scroll.lock().unwrap();
        if let Some(intent) = instant::match_intent(phrase, last_scroll, started, Some(&ctx.app)) {
            let outcome = backend.execute_intent(&intent, ctx).await;
            match outcome {
                Ok(exec) => {
                    if let Intent::Scroll { dx, dy, pages } = &intent {
                        let actual_dy = if *pages != 0.0 {
                            (pages * f64::from(ctx.bounds.height) * instant::PAGE_FRACTION).round()
                                as i32
                        } else {
                            *dy
                        };
                        *self.last_scroll.lock().unwrap() = Some(LastScroll {
                            at: Instant::now(),
                            dx: *dx,
                            dy: actual_dy,
                        });
                    }
                    let record = self.finish_log(
                        norm_phrase,
                        norm_app,
                        ResolutionStep::Direct,
                        0,
                        false,
                        exec.verified,
                        started,
                    );
                    return Ok(ResolutionResult {
                        record,
                        saved: false,
                        error: None,
                    });
                }
                Err(err) => {
                    let record = self.finish_log(
                        norm_phrase,
                        norm_app,
                        ResolutionStep::Direct,
                        0,
                        false,
                        false,
                        started,
                    );
                    return Ok(ResolutionResult {
                        record,
                        saved: false,
                        error: Some(err),
                    });
                }
            }
        }

        // Load saved memory entry for (phrase, app) once for Tiers 2 & 3.
        let cached = self.store.find(&norm_phrase, &norm_app)?;

        // Tier 2: Saved UI Automation selector.
        if let Some(ref entry) = cached
            && let Some(ref selector) = entry.selector
        {
            match backend.find_selector(selector, ctx, self.uia_timeout).await {
                Ok(Some(found)) if found.protected => {
                    // Never keep or act on a password field discovered via saved memory.
                    let _ = self.store.delete(&entry.id);
                    discarded_stale = true;
                }
                Ok(Some(found)) => {
                    if let Some(rect) = found.rect {
                        let center = (
                            rect.x.saturating_add((rect.width / 2) as i32),
                            rect.y.saturating_add((rect.height / 2) as i32),
                        );
                        if let Ok(exec) = backend.execute_at(&entry.action, Some(center), ctx).await
                            && exec.verified
                            && !exec.target_is_password
                        {
                            let _ = self.store.record_hit(&entry.id);
                            let record = self.finish_log(
                                norm_phrase,
                                norm_app,
                                ResolutionStep::UiaSelector,
                                0,
                                discarded_stale,
                                true,
                                started,
                            );
                            return Ok(ResolutionResult {
                                record,
                                saved: false,
                                error: None,
                            });
                        }
                    }
                    let _ = self.store.delete(&entry.id);
                    discarded_stale = true;
                }
                _ => {
                    let _ = self.store.delete(&entry.id);
                    discarded_stale = true;
                }
            }
        }

        // Tier 3: Saved relative window position (only if not already discarded by Tier 2 failure).
        if !discarded_stale
            && let Some(ref entry) = cached
            && let Some(ref pos) = entry.position
        {
            let env_ok = pos.environment_matches(&ctx.app_version, ctx.dpi, ctx.theme);
            let mut verified_hit = false;
            if env_ok
                && let Ok(frame) = backend.capture_frame(ctx).await
            {
                let (px, py) = pos.corner.resolve(ctx.bounds, pos.dx, pos.dy);
                let fx = px - ctx.bounds.x;
                let fy = py - ctx.bounds.y;
                if let Some(live_patch) = PatchSignature::capture(&frame, fx, fy, PATCH_SIZE)
                    && pos.patch.matches(&live_patch, PATCH_MAD_THRESHOLD)
                {
                    if let Ok(exec) = backend.execute_at(&entry.action, Some((px, py)), ctx).await
                        && exec.verified
                        && !exec.target_is_password
                    {
                        let _ = self.store.record_hit(&entry.id);
                        let record = self.finish_log(
                            norm_phrase,
                            norm_app,
                            ResolutionStep::SavedPosition,
                            0,
                            false,
                            true,
                            started,
                        );
                        return Ok(ResolutionResult {
                            record,
                            saved: false,
                            error: None,
                        });
                    }
                    verified_hit = true;
                }
            }
            if !verified_hit || !env_ok {
                let _ = self.store.delete(&entry.id);
                discarded_stale = true;
            }
        }

        // Tier 4: Model lookup -> execute -> verify -> save if non-password.
        model_calls += 1;
        let frame = backend.capture_frame(ctx).await.ok();
        let proposal = match model.locate(phrase, ctx, frame.as_ref()).await {
            Ok(Some(p)) => p,
            Ok(None) => {
                let record = self.finish_log(
                    norm_phrase,
                    norm_app,
                    ResolutionStep::Unresolved,
                    model_calls,
                    discarded_stale,
                    false,
                    started,
                );
                return Ok(ResolutionResult {
                    record,
                    saved: false,
                    error: Some("model did not find a target".into()),
                });
            }
            Err(err) => {
                let record = self.finish_log(
                    norm_phrase,
                    norm_app,
                    ResolutionStep::Unresolved,
                    model_calls,
                    discarded_stale,
                    false,
                    started,
                );
                return Ok(ResolutionResult {
                    record,
                    saved: false,
                    error: Some(err),
                });
            }
        };

        let exec = match backend
            .execute_at(&proposal.action, proposal.target_point, ctx)
            .await
        {
            Ok(e) => e,
            Err(err) => {
                let record = self.finish_log(
                    norm_phrase,
                    norm_app,
                    ResolutionStep::Model,
                    model_calls,
                    discarded_stale,
                    false,
                    started,
                );
                return Ok(ResolutionResult {
                    record,
                    saved: false,
                    error: Some(err),
                });
            }
        };

        let mut saved = false;
        let protected = proposal.is_password || exec.target_is_password;
        if exec.verified && !protected {
            let position = proposal.target_point.and_then(|(px, py)| {
                let img = frame.as_ref()?;
                let fx = px - ctx.bounds.x;
                let fy = py - ctx.bounds.y;
                let patch = PatchSignature::capture(img, fx, fy, PATCH_SIZE)?;
                let (corner, dx, dy) = AnchorCorner::nearest(ctx.bounds, px, py);
                Some(RelativePosition {
                    corner,
                    dx,
                    dy,
                    app_version: ctx.app_version.clone(),
                    dpi: ctx.dpi,
                    theme: ctx.theme,
                    patch,
                })
            });
            // Never persist typed text from unknown fields if the target was flagged protected.
            if self
                .store
                .upsert(
                    &norm_phrase,
                    &norm_app,
                    proposal.action,
                    proposal.selector,
                    position,
                    false,
                )
                .is_ok()
            {
                saved = true;
            }
        }

        let record = self.finish_log(
            norm_phrase,
            norm_app,
            ResolutionStep::Model,
            model_calls,
            discarded_stale,
            exec.verified,
            started,
        );
        Ok(ResolutionResult {
            record,
            saved,
            error: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_log(
        &self,
        phrase: String,
        app: String,
        step: ResolutionStep,
        model_calls: u32,
        discarded_stale: bool,
        verified: bool,
        started: Instant,
    ) -> ResolutionRecord {
        let record = ResolutionRecord {
            timestamp_ms: now_unix_ms(),
            phrase,
            app,
            step,
            model_calls,
            discarded_stale,
            verified,
            elapsed_us: started.elapsed().as_micros() as u64,
        };
        tracing::info!(
            target: "aries::memory",
            step = ?record.step,
            model_calls = record.model_calls,
            discarded_stale = record.discarded_stale,
            verified = record.verified,
            elapsed_us = record.elapsed_us,
            app = %record.app,
            "action_resolved"
        );
        let _ = self.store.append_resolution(&record);
        record
    }
}

/// Convert a `MouseClickButton` into its lowercase string label.
pub fn button_label(button: MouseClickButton) -> &'static str {
    match button {
        MouseClickButton::Left => "left",
        MouseClickButton::Right => "right",
        MouseClickButton::Middle => "middle",
    }
}
