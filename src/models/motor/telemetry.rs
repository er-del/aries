//! Optional, call-scoped measurements across the core model traits.
//! No global session registry, prompts, images, credentials or verdict text.
use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::control::permission::{ActionSource, PermissionMode};
use crate::desktop::Rect;
use crate::telemetry::action_log::{ActionLogRecord, ActionOutcome, now_unix_ms, redact_secrets};

const MAX_TARGET_SUMMARY_CHARS: usize = 120;
const REDACTED_TARGET_PREFIX: &str = "[redacted sensitive target]";
static POINTER_SEQ: AtomicU64 = AtomicU64::new(1);

/// Grounding path used to resolve a pointer or semantic target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GroundingMethod {
    Point,
    Query,
    Node,
    Ocr,
}

impl GroundingMethod {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Query => "query",
            Self::Node => "node",
            Self::Ocr => "ocr",
        }
    }
}

/// Outcome recorded for one target resolution or pointer/semantic action attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TargetHitOutcome {
    Hit,
    Missed,
    Refused,
    Unverified,
    Invoked,
    Unknown,
}

impl TargetHitOutcome {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Hit => "hit",
            Self::Missed => "missed",
            Self::Refused => "refused",
            Self::Unverified => "unverified",
            Self::Invoked => "invoked",
            Self::Unknown => "unknown",
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn to_action_outcome(self) -> ActionOutcome {
        match self {
            Self::Hit | Self::Invoked => ActionOutcome::Verified,
            Self::Missed => ActionOutcome::Failed,
            Self::Refused => ActionOutcome::Blocked,
            Self::Unverified | Self::Unknown => ActionOutcome::AppliedUnverified,
        }
    }
}

/// Redacted measurement of a single grounding/click/invoke attempt.
/// Never stores passwords, raw sensitive labels, or typed text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PointerAccuracyRecord {
    pub timestamp_ms: u64,
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_id: Option<u64>,
    pub method: GroundingMethod,
    pub target_summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bounds: Option<Rect>,
    pub outcome: TargetHitOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_error_px: Option<f32>,
    #[serde(default)]
    pub sensitive_redacted: bool,
}

/// Redact and bound a target label before storing or logging it.
/// Sensitive targets (e.g., password fields or Credentials risk) are replaced completely.
pub(crate) fn sanitize_target(raw: &str, sensitive: bool) -> (String, bool) {
    if sensitive {
        if raw.starts_with(REDACTED_TARGET_PREFIX) {
            return (raw.chars().take(MAX_TARGET_SUMMARY_CHARS).collect(), true);
        }
        return (
            format!("{REDACTED_TARGET_PREFIX} ({} chars)", raw.chars().count()),
            true,
        );
    }
    let cleaned = redact_secrets(raw);
    let changed = cleaned != raw;
    let clipped: String = cleaned.chars().take(MAX_TARGET_SUMMARY_CHARS).collect();
    (clipped, changed)
}

/// Return a finite, non-negative pixel error or `None` for invalid floats.
fn sanitize_pixel_error(err: Option<f32>) -> Option<f32> {
    err.filter(|v| v.is_finite() && *v >= 0.0)
}

/// Euclidean distance in physical pixels between expected and actual hit points.
/// Computed in `f64` to avoid integer overflow on wide virtual desktops.
pub(crate) fn pixel_error(expected: (i32, i32), actual: (i32, i32)) -> f32 {
    let dx = f64::from(actual.0) - f64::from(expected.0);
    let dy = f64::from(actual.1) - f64::from(expected.1);
    dx.hypot(dy) as f32
}

/// Distance in physical pixels from `actual` to the nearest pixel inside `bounds`
/// (`0.0` when contained in the half-open rect `[x, x + width) x [y, y + height)`).
pub(crate) fn bounds_pixel_error(bounds: Rect, actual: (i32, i32)) -> f32 {
    if bounds.width == 0 || bounds.height == 0 {
        return pixel_error((bounds.x, bounds.y), actual);
    }
    let min_x = i64::from(bounds.x);
    let min_y = i64::from(bounds.y);
    let max_x = min_x + i64::from(bounds.width) - 1;
    let max_y = min_y + i64::from(bounds.height) - 1;
    let ax = i64::from(actual.0);
    let ay = i64::from(actual.1);
    let cx = ax.clamp(min_x, max_x);
    let cy = ay.clamp(min_y, max_y);
    let dx = (ax - cx) as f64;
    let dy = (ay - cy) as f64;
    dx.hypot(dy) as f32
}

/// Next monotonic sequence number for pointer-accuracy records.
pub(crate) fn next_pointer_sequence() -> u64 {
    POINTER_SEQ.fetch_add(1, Ordering::Relaxed)
}

impl PointerAccuracyRecord {
    pub(crate) fn new(
        method: GroundingMethod,
        raw_target: &str,
        sensitive: bool,
        target_bounds: Option<Rect>,
        observation_id: Option<u64>,
        outcome: TargetHitOutcome,
        pixel_error_px: Option<f32>,
    ) -> Self {
        let (target_summary, sensitive_redacted) = sanitize_target(raw_target, sensitive);
        Self {
            timestamp_ms: now_unix_ms(),
            sequence: next_pointer_sequence(),
            observation_id,
            method,
            target_summary,
            target_bounds,
            outcome,
            pixel_error_px: sanitize_pixel_error(pixel_error_px),
            sensitive_redacted,
        }
    }

    /// Return a copy with target text re-redacted and pixel error validated.
    pub(crate) fn sanitized(&self) -> Self {
        let (target_summary, sensitive_redacted) =
            sanitize_target(&self.target_summary, self.sensitive_redacted);
        Self {
            timestamp_ms: self.timestamp_ms,
            sequence: self.sequence,
            observation_id: self.observation_id,
            method: self.method,
            target_summary,
            target_bounds: self.target_bounds,
            outcome: self.outcome,
            pixel_error_px: sanitize_pixel_error(self.pixel_error_px),
            sensitive_redacted,
        }
    }

    /// Compact redacted metadata string suitable for `ActionLogRecord::reason`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn reason_summary(&self) -> String {
        let mut parts = vec![
            format!("outcome={}", self.outcome.as_str()),
            format!("seq={}", self.sequence),
        ];
        if let Some(obs) = self.observation_id {
            parts.push(format!("obs={obs}"));
        }
        if let Some(err) = sanitize_pixel_error(self.pixel_error_px) {
            parts.push(format!("err_px={err:.1}"));
        }
        if let Some(b) = self.target_bounds {
            parts.push(format!("bounds={},{},{}x{}", b.x, b.y, b.width, b.height));
        }
        parts.join(" ")
    }

    /// Single-line redacted summary suitable for diagnostics/debug logging.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn summary_line(&self) -> String {
        let safe = self.sanitized();
        format!(
            "method={} {} target={}",
            safe.method.as_str(),
            safe.reason_summary(),
            safe.target_summary
        )
    }

    /// Convert into a redacted `ActionLogRecord` for emission via `TelemetrySink`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn to_action_log_record(
        &self,
        session_id: String,
        source: ActionSource,
        permission_mode: PermissionMode,
    ) -> ActionLogRecord {
        let safe = self.sanitized();
        ActionLogRecord {
            timestamp_ms: safe.timestamp_ms,
            session_id,
            source,
            permission_mode,
            action_kind: format!("pointer_{}", safe.method.as_str()),
            target_summary: safe.target_summary.clone(),
            risk_category: None,
            outcome: safe.outcome.to_action_outcome(),
            sensitive_redacted: safe.sensitive_redacted,
            reason: Some(safe.reason_summary()),
        }
    }
}

#[derive(Default)]
pub(crate) struct Trace {
    pub adapter: Option<&'static str>,
    pub model: Option<String>,
    pub server_latency_ms: Option<f64>,
    pub handshake: Option<Duration>,
    pub steps: Vec<Step>,
    pub vla_frame_age_ms: Vec<f64>,
    pub vla_first_row_ready_lag_ms: Vec<f64>,
    pub pointer_accuracy: Vec<PointerAccuracyRecord>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct Cache {
    pub global_hit: bool,
    pub fovea_hit: bool,
    pub frame_hits: Option<u64>,
    pub frame_misses: Option<u64>,
}

pub(crate) struct Step {
    pub observation_id: u64,
    pub old_frame_id: Option<u64>,
    pub frame_id: u64,
    pub first_frame_id: u64,
    pub elapsed: Duration,
    pub inference_ms: f64,
    pub cache: Option<Cache>,
    pub status: &'static str,
}

tokio::task_local! {
    static TRACE: Arc<Mutex<Trace>>;
    static MOTION: RefCell<MotionTrace>;
}

pub(crate) async fn measure<T>(work: impl Future<Output = T>) -> (T, Trace) {
    let data = Arc::new(Mutex::new(Trace::default()));
    let result = TRACE.scope(data.clone(), work).await;
    let trace = std::mem::take(&mut *data.lock().unwrap());
    (result, trace)
}

pub(crate) fn record(update: impl FnOnce(&mut Trace)) {
    let _ = TRACE.try_with(|data| update(&mut data.lock().unwrap()));
}

/// Propagate this call's recorder into its WebSocket driver only.
pub(super) fn spawn(worker: impl Future<Output = ()> + Send + 'static) {
    if let Ok(data) = TRACE.try_with(Arc::clone) {
        tokio::spawn(TRACE.scope(data, worker));
    } else {
        tokio::spawn(worker);
    }
}

// Only the actuator task writes these counters. Keep peak drift so a single
// missed deadline is visible even on a long trajectory.
struct MotionTrace {
    started: Instant,
    first_motion: Option<Duration>,
    scheduled_rows: u64,
    schedule_drift: Duration,
    edge_rows: u64,
    edge_drift: Duration,
    coalesced_rows: u64,
    expired_edges: u64,
    release: Option<Duration>,
}

impl Drop for MotionTrace {
    fn drop(&mut self) {
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        tracing::debug!(
            target: "aries::fluidity",
            first_motion_ms = self.first_motion.map(ms),
            scheduled_rows = self.scheduled_rows,
            schedule_drift_ms = (self.scheduled_rows > 0).then(|| ms(self.schedule_drift)),
            edge_rows = self.edge_rows,
            edge_drift_ms = (self.edge_rows > 0).then(|| ms(self.edge_drift)),
            coalesced_rows = self.coalesced_rows,
            expired_edges = self.expired_edges,
            release_ms = self.release.map(ms),
        );
    }
}

pub(crate) async fn scope_motion<T>(work: impl Future<Output = T>) -> T {
    let trace = MotionTrace {
        started: Instant::now(),
        first_motion: None,
        scheduled_rows: 0,
        schedule_drift: Duration::ZERO,
        edge_rows: 0,
        edge_drift: Duration::ZERO,
        coalesced_rows: 0,
        expired_edges: 0,
        release: None,
    };
    MOTION.scope(RefCell::new(trace), work).await
}

fn record_motion(update: impl FnOnce(&mut MotionTrace)) {
    let _ = MOTION.try_with(|trace| update(&mut trace.borrow_mut()));
}

pub(crate) fn record_first_motion() {
    record_motion(|trace| {
        if trace.first_motion.is_none() {
            trace.first_motion = Some(trace.started.elapsed());
        }
    });
}

pub(crate) fn record_schedule_drift(drift: Duration, edge: bool) {
    record_motion(|trace| {
        trace.scheduled_rows += 1;
        trace.schedule_drift = trace.schedule_drift.max(drift);
        if edge {
            trace.edge_rows += 1;
            trace.edge_drift = trace.edge_drift.max(drift);
        }
    });
}

pub(crate) fn record_coalesced() {
    record_motion(|trace| trace.coalesced_rows += 1);
}

pub(crate) fn record_expired_edge() {
    record_motion(|trace| trace.expired_edges += 1);
}

pub(crate) fn record_release(elapsed: Duration) {
    record_motion(|trace| trace.release = Some(elapsed));
}

/// Emit a redacted pointer-accuracy record to tracing and, when scoped inside
/// `measure(...)`, to the current call's `Trace`. Never panics on poisoned locks
/// and never writes secrets or raw sensitive labels.
pub(crate) fn record_pointer_accuracy(record: PointerAccuracyRecord) {
    let safe = record.sanitized();
    tracing::debug!(
        target: "aries::pointer_accuracy",
        sequence = safe.sequence,
        observation_id = safe.observation_id,
        method = safe.method.as_str(),
        outcome = safe.outcome.as_str(),
        pixel_error_px = safe.pixel_error_px,
        sensitive_redacted = safe.sensitive_redacted,
        target = %safe.target_summary,
    );
    let _ = TRACE.try_with(|data| {
        if let Ok(mut trace) = data.lock() {
            trace.pointer_accuracy.push(safe);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_error_computes_exact_and_large_distances_without_overflow() {
        assert_eq!(pixel_error((10, 20), (10, 20)), 0.0);
        assert!((pixel_error((0, 0), (3, 4)) - 5.0).abs() < 1e-6);
        assert!((pixel_error((-100, -50), (-97, -46)) - 5.0).abs() < 1e-6);
        let wide = pixel_error((i32::MIN, 0), (i32::MAX, 0));
        assert!(wide.is_finite() && wide > 0.0);
    }

    #[test]
    fn bounds_pixel_error_is_zero_inside_and_distance_outside() {
        let rect = Rect {
            x: 100,
            y: 200,
            width: 50,
            height: 40,
        };
        assert_eq!(bounds_pixel_error(rect, (100, 200)), 0.0);
        assert_eq!(bounds_pixel_error(rect, (149, 239)), 0.0);
        assert!((bounds_pixel_error(rect, (150, 239)) - 1.0).abs() < 1e-6);
        assert!((bounds_pixel_error(rect, (97, 196)) - 5.0).abs() < 1e-6);
        let empty = Rect {
            x: 10,
            y: 20,
            width: 0,
            height: 0,
        };
        assert!((bounds_pixel_error(empty, (13, 24)) - 5.0).abs() < 1e-6);
    }

    #[test]
    fn target_redaction_strips_sensitive_text_and_tokens() {
        let sensitive = PointerAccuracyRecord::new(
            GroundingMethod::Node,
            "my-secret-password",
            true,
            None,
            Some(7),
            TargetHitOutcome::Refused,
            None,
        );
        assert!(sensitive.sensitive_redacted);
        assert!(!sensitive.target_summary.contains("my-secret-password"));
        assert!(sensitive.target_summary.contains(REDACTED_TARGET_PREFIX));
        // Idempotent re-sanitization keeps the original redacted summary.
        assert_eq!(
            sensitive.sanitized().target_summary,
            sensitive.target_summary
        );

        let token = PointerAccuracyRecord::new(
            GroundingMethod::Ocr,
            "Login with sk-1234567890abcdef",
            false,
            Some(Rect {
                x: -10,
                y: 20,
                width: 80,
                height: 24,
            }),
            Some(8),
            TargetHitOutcome::Hit,
            Some(1.5),
        );
        assert!(token.sensitive_redacted);
        assert!(!token.target_summary.contains("sk-1234567890abcdef"));
        assert!(token.target_summary.contains("[redacted]"));
        let line = token.summary_line();
        assert!(line.contains("method=ocr"));
        assert!(line.contains("outcome=hit"));
        assert!(line.contains("err_px=1.5"));
        assert!(line.contains("obs=8"));
        assert!(!line.contains("sk-1234567890abcdef"));
    }

    #[test]
    fn invalid_pixel_errors_are_dropped_and_action_log_mapping_matches_outcomes() {
        let cases = [
            (TargetHitOutcome::Hit, ActionOutcome::Verified),
            (TargetHitOutcome::Invoked, ActionOutcome::Verified),
            (TargetHitOutcome::Missed, ActionOutcome::Failed),
            (TargetHitOutcome::Refused, ActionOutcome::Blocked),
            (
                TargetHitOutcome::Unverified,
                ActionOutcome::AppliedUnverified,
            ),
            (TargetHitOutcome::Unknown, ActionOutcome::AppliedUnverified),
        ];
        for (outcome, expected) in cases {
            let rec = PointerAccuracyRecord::new(
                GroundingMethod::Query,
                "Submit",
                false,
                None,
                Some(12),
                outcome,
                Some(f32::NAN),
            );
            assert_eq!(rec.pixel_error_px, None);
            let log =
                rec.to_action_log_record("sess-1".into(), ActionSource::Model, PermissionMode::Ask);
            assert_eq!(log.outcome, expected);
            assert_eq!(log.action_kind, "pointer_query");
            assert!(log.reason.as_deref().unwrap_or("").contains("obs=12"));
        }
        let neg = PointerAccuracyRecord::new(
            GroundingMethod::Point,
            "pt(1,2)",
            false,
            None,
            None,
            TargetHitOutcome::Hit,
            Some(-2.0),
        );
        assert_eq!(neg.pixel_error_px, None);
        let inf = PointerAccuracyRecord::new(
            GroundingMethod::Point,
            "pt(1,2)",
            false,
            None,
            None,
            TargetHitOutcome::Hit,
            Some(f32::INFINITY),
        );
        assert_eq!(inf.pixel_error_px, None);
    }

    #[tokio::test]
    async fn record_pointer_accuracy_collects_sanitized_records_in_trace_scope() {
        let ((), trace) = measure(async {
            let raw = PointerAccuracyRecord {
                timestamp_ms: 1_700_000_000_000,
                sequence: next_pointer_sequence(),
                observation_id: Some(42),
                method: GroundingMethod::Ocr,
                target_summary: "key sk-abcdef1234567890".into(),
                target_bounds: None,
                outcome: TargetHitOutcome::Unverified,
                pixel_error_px: Some(2.25),
                sensitive_redacted: false,
            };
            record_pointer_accuracy(raw);
            let second = PointerAccuracyRecord::new(
                GroundingMethod::Node,
                "OK",
                false,
                None,
                Some(43),
                TargetHitOutcome::Invoked,
                Some(0.0),
            );
            record_pointer_accuracy(second);
        })
        .await;
        assert_eq!(trace.pointer_accuracy.len(), 2);
        assert!(trace.pointer_accuracy[0].sensitive_redacted);
        assert!(
            !trace.pointer_accuracy[0]
                .target_summary
                .contains("sk-abcdef1234567890")
        );
        assert!(trace.pointer_accuracy[1].sequence > trace.pointer_accuracy[0].sequence);
        assert_eq!(trace.pointer_accuracy[1].outcome, TargetHitOutcome::Invoked);
    }
}
