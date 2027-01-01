//! Rate-limit backoff, opt-in failover, health tracking, and first-screenshot disclosure.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::models::{ModelError, registry::ProviderHosting};

/// Exponential backoff settings for HTTP 429 / transient rate-limit responses.
#[derive(Clone, Debug)]
pub struct BackoffPolicy {
    pub max_retries: usize,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub request_timeout: Option<Duration>,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(10),
            request_timeout: Some(Duration::from_secs(45)),
        }
    }
}

impl BackoffPolicy {
    /// Returns the delay to wait before retry `attempt` (0-indexed), honoring
    /// a server-supplied `Retry-After` duration when present.
    pub fn delay_for(&self, attempt: usize, retry_after: Option<Duration>) -> Duration {
        if let Some(server) = retry_after {
            return server.min(self.max_delay);
        }
        let mult = 1u32.checked_shl(attempt as u32).unwrap_or(u32::MAX);
        self.base_delay.saturating_mul(mult).min(self.max_delay)
    }
}

/// Parses an integer-seconds `Retry-After` HTTP header value.
pub fn parse_retry_after(header_value: &str) -> Option<Duration> {
    let secs = header_value.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(secs))
}

/// A provider target participating in a failover chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailoverTarget {
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub hosting: ProviderHosting,
}

/// Evaluates whether failover from `primary` to `secondary` is permitted.
#[derive(Clone, Debug)]
pub struct FailoverPolicy {
    pub primary: FailoverTarget,
    pub secondary: Option<FailoverTarget>,
    /// Explicitly false by default: local models never fail over to hosted ones
    /// without the user's consent.
    pub allow_local_to_cloud_failover: bool,
}

impl FailoverPolicy {
    pub fn new(primary: FailoverTarget) -> Self {
        Self {
            primary,
            secondary: None,
            allow_local_to_cloud_failover: false,
        }
    }

    pub fn with_secondary(mut self, secondary: FailoverTarget) -> Self {
        self.secondary = Some(secondary);
        self
    }

    pub fn with_local_to_cloud_consent(mut self, allow: bool) -> Self {
        self.allow_local_to_cloud_failover = allow;
        self
    }

    /// Returns the secondary target if configured and allowed by the privacy boundary.
    pub fn permitted_secondary(&self) -> Result<Option<&FailoverTarget>, ModelError> {
        let Some(secondary) = self.secondary.as_ref() else {
            return Ok(None);
        };
        if self.primary.hosting == ProviderHosting::Local
            && secondary.hosting == ProviderHosting::Hosted
            && !self.allow_local_to_cloud_failover
        {
            return Err(ModelError::Unavailable(format!(
                "Refusing to fail over from local provider '{}' to hosted provider '{}' without explicit consent.",
                self.primary.name, secondary.name
            )));
        }
        Ok(Some(secondary))
    }

    /// Returns ordered targets, enforcing the local-to-cloud privacy boundary.
    pub fn ordered_candidates(&self) -> Result<Vec<&FailoverTarget>, ModelError> {
        let mut out = vec![&self.primary];
        if let Some(secondary) = self.permitted_secondary()? {
            out.push(secondary);
        }
        Ok(out)
    }
}

/// Sanitizes provider errors, health records, and log summaries so API keys,
/// auth headers, bearer tokens, JWTs, and credentialed URLs never leak.
pub fn redact_error_summary(raw: &str) -> String {
    const MAX_LEN: usize = 160;
    let first = crate::privacy_shield::redact_secrets(raw);
    let scrubbed = redact_key_value_headers(&first);
    let cleaned: String = scrubbed
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(MAX_LEN)
        .collect();
    cleaned.trim().to_owned()
}

/// Returns a copy of `err` whose message payload has been passed through [`redact_error_summary`].
pub fn redact_model_error(err: ModelError) -> ModelError {
    match err {
        ModelError::Config(msg) => ModelError::Config(redact_error_summary(&msg)),
        ModelError::Unavailable(msg) => ModelError::Unavailable(redact_error_summary(&msg)),
        ModelError::Transport(msg) => ModelError::Transport(redact_error_summary(&msg)),
        ModelError::Http { status, message } => ModelError::Http {
            status,
            message: redact_error_summary(&message),
        },
        ModelError::Rpc { code, message } => ModelError::Rpc {
            code,
            message: redact_error_summary(&message),
        },
        ModelError::Protocol(msg) => ModelError::Protocol(redact_error_summary(&msg)),
        other => other,
    }
}

fn redact_key_value_headers(input: &str) -> String {
    const KEYS: &[&str] = &[
        "x-api-key",
        "x-goog-api-key",
        "authorization",
        "api-key",
        "api_key",
        "access_token",
        "auth_token",
        "token",
        "secret",
        "password",
    ];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let at_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if at_boundary
            && let Some(key) = KEYS.iter().find(|k| {
                let kb = k.as_bytes();
                i + kb.len() < bytes.len() && bytes[i..i + kb.len()].eq_ignore_ascii_case(kb)
            })
        {
            let mut pos = i + key.len();
            while pos < bytes.len() && bytes[pos] == b' ' {
                pos += 1;
            }
            if pos < bytes.len() && matches!(bytes[pos], b':' | b'=') {
                out.push_str(&input[i..=pos]);
                pos += 1;
                while pos < bytes.len() && bytes[pos] == b' ' {
                    out.push(' ');
                    pos += 1;
                }
                let val_start = pos;
                while pos < bytes.len()
                    && !matches!(
                        bytes[pos],
                        b' ' | b'\t' | b'\r' | b'\n' | b',' | b';' | b'&' | b'"' | b'\'' | b')'
                    )
                {
                    pos += 1;
                }
                if pos > val_start {
                    out.push_str("[redacted]");
                    i = pos;
                    continue;
                }
            }
        }
        let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&input[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Classification of model/provider failures for failover and cooldown decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    RateLimited,
    QuotaExhausted,
    TransientTransport,
    Timeout,
    Permanent,
}

impl FailureKind {
    pub fn is_failover_eligible(self) -> bool {
        !matches!(self, Self::Permanent)
    }
}

fn has_quota_hint(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("quota")
        || lower.contains("billing")
        || lower.contains("insufficient")
        || lower.contains("limit reached")
}

/// Classifies a [`ModelError`] deterministically for failover and health accounting.
pub fn classify_model_error(err: &ModelError) -> FailureKind {
    match err {
        ModelError::Http { status: 402, .. } => FailureKind::QuotaExhausted,
        ModelError::Http {
            status: 429,
            message,
        } => {
            if has_quota_hint(message) {
                FailureKind::QuotaExhausted
            } else {
                FailureKind::RateLimited
            }
        }
        ModelError::Http {
            status: 408 | 500 | 502 | 503 | 504,
            ..
        } => FailureKind::TransientTransport,
        ModelError::Rpc { code: 429, message } => {
            if has_quota_hint(message) {
                FailureKind::QuotaExhausted
            } else {
                FailureKind::RateLimited
            }
        }
        ModelError::Rpc {
            code: 500..=599, ..
        } => FailureKind::TransientTransport,
        ModelError::Transport(message) => {
            if has_quota_hint(message) {
                FailureKind::QuotaExhausted
            } else {
                FailureKind::TransientTransport
            }
        }
        ModelError::Io { .. } => FailureKind::TransientTransport,
        ModelError::DeadlineExceeded => FailureKind::Timeout,
        ModelError::Config(_)
        | ModelError::MissingEnv { .. }
        | ModelError::Unsupported(_)
        | ModelError::Protocol(_)
        | ModelError::Unavailable(_)
        | ModelError::Cancelled
        | ModelError::Http { .. }
        | ModelError::Rpc { .. } => FailureKind::Permanent,
    }
}

/// Health state of a configured provider endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderHealthState {
    Healthy,
    Cooldown,
    HalfOpen,
}

/// Cooldown and circuit-breaker parameters for [`ProviderHealthTracker`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealthPolicy {
    /// Consecutive transient failures required before entering cooldown.
    pub failure_threshold: u32,
    pub base_cooldown: Duration,
    pub max_cooldown: Duration,
    pub quota_cooldown: Duration,
}

impl Default for HealthPolicy {
    fn default() -> Self {
        Self {
            failure_threshold: 1,
            base_cooldown: Duration::from_secs(5),
            max_cooldown: Duration::from_secs(60),
            quota_cooldown: Duration::from_secs(60),
        }
    }
}

impl HealthPolicy {
    fn cooldown_for(
        &self,
        kind: FailureKind,
        consecutive_failures: u32,
        retry_after: Option<Duration>,
    ) -> Duration {
        if let Some(server) = retry_after {
            return server.min(self.max_cooldown);
        }
        if kind == FailureKind::QuotaExhausted {
            return self.quota_cooldown.min(self.max_cooldown);
        }
        let exp = consecutive_failures.saturating_sub(self.failure_threshold);
        let mult = 1u32.checked_shl(exp.min(31)).unwrap_or(u32::MAX);
        self.base_cooldown
            .saturating_mul(mult)
            .min(self.max_cooldown)
    }
}

/// Redacted read-only snapshot of a single provider's health state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderHealthSnapshot {
    pub provider: String,
    pub state: ProviderHealthState,
    pub consecutive_failures: u32,
    pub cooldown_remaining: Option<Duration>,
    pub last_failure_kind: Option<FailureKind>,
    pub last_error_summary: Option<String>,
    pub probe_in_flight: bool,
}

#[derive(Clone, Debug)]
struct ProviderHealthRecord {
    state: ProviderHealthState,
    consecutive_failures: u32,
    cooldown_until: Option<Instant>,
    last_failure_kind: Option<FailureKind>,
    last_error_summary: Option<String>,
    probe_in_flight: bool,
}

impl Default for ProviderHealthRecord {
    fn default() -> Self {
        Self {
            state: ProviderHealthState::Healthy,
            consecutive_failures: 0,
            cooldown_until: None,
            last_failure_kind: None,
            last_error_summary: None,
            probe_in_flight: false,
        }
    }
}

impl ProviderHealthRecord {
    fn refresh(&mut self, now: Instant) {
        if self.state == ProviderHealthState::Cooldown
            && let Some(until) = self.cooldown_until
            && now >= until
        {
            self.state = ProviderHealthState::HalfOpen;
            self.cooldown_until = None;
            self.probe_in_flight = false;
        }
    }

    fn snapshot(&self, provider: &str, now: Instant) -> ProviderHealthSnapshot {
        let cooldown_remaining = match (self.state, self.cooldown_until) {
            (ProviderHealthState::Cooldown, Some(until)) if until > now => Some(until - now),
            _ => None,
        };
        ProviderHealthSnapshot {
            provider: provider.to_owned(),
            state: self.state,
            consecutive_failures: self.consecutive_failures,
            cooldown_remaining,
            last_failure_kind: self.last_failure_kind,
            last_error_summary: self.last_error_summary.clone(),
            probe_in_flight: self.probe_in_flight,
        }
    }
}

/// Thread-safe per-provider health, cooldown, and half-open probe tracker.
/// All stored error summaries are redacted before entering state.
#[derive(Clone, Debug)]
pub struct ProviderHealthTracker {
    policy: HealthPolicy,
    records: Arc<Mutex<BTreeMap<String, ProviderHealthRecord>>>,
}

impl Default for ProviderHealthTracker {
    fn default() -> Self {
        Self::new(HealthPolicy::default())
    }
}

impl ProviderHealthTracker {
    pub fn new(policy: HealthPolicy) -> Self {
        Self {
            policy,
            records: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn policy(&self) -> &HealthPolicy {
        &self.policy
    }

    pub fn record_success(&self, provider: &str) {
        self.record_success_at(provider, Instant::now());
    }

    pub fn record_success_at(&self, provider: &str, _now: Instant) {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let record = records.entry(provider.to_owned()).or_default();
        *record = ProviderHealthRecord::default();
    }

    pub fn record_failure(
        &self,
        provider: &str,
        kind: FailureKind,
        retry_after: Option<Duration>,
        raw_error: &str,
    ) -> ProviderHealthSnapshot {
        self.record_failure_at(provider, kind, retry_after, raw_error, Instant::now())
    }

    pub fn record_failure_at(
        &self,
        provider: &str,
        kind: FailureKind,
        retry_after: Option<Duration>,
        raw_error: &str,
        now: Instant,
    ) -> ProviderHealthSnapshot {
        let summary = redact_error_summary(raw_error);
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let record = records.entry(provider.to_owned()).or_default();
        record.refresh(now);
        record.probe_in_flight = false;
        record.last_failure_kind = Some(kind);
        record.last_error_summary = (!summary.is_empty()).then_some(summary);
        if kind.is_failover_eligible() {
            record.consecutive_failures = record.consecutive_failures.saturating_add(1);
            let open_cooldown = kind == FailureKind::QuotaExhausted
                || record.state == ProviderHealthState::HalfOpen
                || record.consecutive_failures >= self.policy.failure_threshold.max(1);
            if open_cooldown {
                let cooldown =
                    self.policy
                        .cooldown_for(kind, record.consecutive_failures, retry_after);
                record.state = ProviderHealthState::Cooldown;
                record.cooldown_until = now.checked_add(cooldown);
            }
        }
        record.snapshot(provider, now)
    }

    pub fn state_at(&self, provider: &str, now: Instant) -> ProviderHealthState {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(record) = records.get_mut(provider) else {
            return ProviderHealthState::Healthy;
        };
        record.refresh(now);
        record.state
    }

    /// Claims a provider attempt. Healthy providers are always claimable;
    /// HalfOpen providers allow a single concurrent probe; Cooldown providers return `false`.
    pub fn try_claim_at(&self, provider: &str, now: Instant) -> bool {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let record = records.entry(provider.to_owned()).or_default();
        record.refresh(now);
        match record.state {
            ProviderHealthState::Healthy => true,
            ProviderHealthState::Cooldown => false,
            ProviderHealthState::HalfOpen => {
                if record.probe_in_flight {
                    false
                } else {
                    record.probe_in_flight = true;
                    true
                }
            }
        }
    }

    pub fn release_probe(&self, provider: &str) {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(record) = records.get_mut(provider) {
            record.probe_in_flight = false;
        }
    }

    pub fn snapshot(&self, provider: &str) -> ProviderHealthSnapshot {
        self.snapshot_at(provider, Instant::now())
    }

    pub fn snapshot_at(&self, provider: &str, now: Instant) -> ProviderHealthSnapshot {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        match records.get_mut(provider) {
            Some(record) => {
                record.refresh(now);
                record.snapshot(provider, now)
            }
            None => ProviderHealthRecord::default().snapshot(provider, now),
        }
    }

    pub fn all_snapshots(&self) -> Vec<ProviderHealthSnapshot> {
        self.all_snapshots_at(Instant::now())
    }

    pub fn all_snapshots_at(&self, now: Instant) -> Vec<ProviderHealthSnapshot> {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        records
            .iter_mut()
            .map(|(name, record)| {
                record.refresh(now);
                record.snapshot(name, now)
            })
            .collect()
    }
}

/// Deterministic ordered chain of failover candidates enforcing local-to-cloud consent.
#[derive(Clone, Debug)]
pub struct FailoverChain {
    targets: Vec<FailoverTarget>,
    allow_local_to_cloud_failover: bool,
}

impl FailoverChain {
    pub fn new(targets: Vec<FailoverTarget>) -> Self {
        Self {
            targets,
            allow_local_to_cloud_failover: false,
        }
    }

    pub fn from_policy(policy: &FailoverPolicy) -> Self {
        let mut targets = vec![policy.primary.clone()];
        if let Some(secondary) = &policy.secondary {
            targets.push(secondary.clone());
        }
        Self {
            targets,
            allow_local_to_cloud_failover: policy.allow_local_to_cloud_failover,
        }
    }

    pub fn with_local_to_cloud_consent(mut self, allow: bool) -> Self {
        self.allow_local_to_cloud_failover = allow;
        self
    }

    pub fn targets(&self) -> &[FailoverTarget] {
        &self.targets
    }

    /// Returns whether transitioning from `from` to `to` obeys the privacy boundary.
    pub fn check_transition(
        &self,
        from: &FailoverTarget,
        to: &FailoverTarget,
    ) -> Result<(), ModelError> {
        if from.hosting == ProviderHosting::Local
            && to.hosting == ProviderHosting::Hosted
            && !self.allow_local_to_cloud_failover
        {
            return Err(ModelError::Unavailable(format!(
                "Refusing to fail over from local provider '{}' to hosted provider '{}' without explicit consent.",
                from.name, to.name
            )));
        }
        Ok(())
    }

    /// Validates privacy constraints and returns the ordered candidate targets.
    /// Does not claim half-open probes; callers must claim each target before calling it.
    pub fn eligible_targets_at(
        &self,
        tracker: &ProviderHealthTracker,
        now: Instant,
    ) -> Result<Vec<FailoverTarget>, ModelError> {
        let Some(first) = self.targets.first() else {
            return Err(ModelError::Config(
                "Failover chain has no configured providers".into(),
            ));
        };
        let mut eligible = Vec::new();
        let mut blocked_cloud: Option<&FailoverTarget> = None;
        for target in &self.targets {
            if first.hosting == ProviderHosting::Local
                && target.hosting == ProviderHosting::Hosted
                && !self.allow_local_to_cloud_failover
            {
                if blocked_cloud.is_none() {
                    blocked_cloud = Some(target);
                }
                continue;
            }
            if tracker.state_at(&target.name, now) != ProviderHealthState::Cooldown {
                eligible.push(target.clone());
            }
        }
        if eligible.is_empty()
            && let Some(hosted) = blocked_cloud
        {
            return Err(ModelError::Unavailable(format!(
                "Refusing to fail over from local provider '{}' to hosted provider '{}' without explicit consent.",
                first.name, hosted.name
            )));
        }
        Ok(eligible)
    }
}

/// Guards against replaying or failing over a model turn after any desktop
/// action step has been submitted or executed.
#[derive(Clone, Debug, Default)]
pub struct ActionReplayGuard {
    action_submitted: Arc<AtomicBool>,
}

impl ActionReplayGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_action_submitted(&self) {
        self.action_submitted.store(true, Ordering::Release);
    }

    pub fn has_submitted_action(&self) -> bool {
        self.action_submitted.load(Ordering::Acquire)
    }

    pub fn can_failover(&self, err: &ModelError) -> bool {
        !self.has_submitted_action() && classify_model_error(err).is_failover_eligible()
    }
}

/// Outcome metadata returned by [`execute_failover_call`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailoverOutcome<T> {
    pub value: T,
    pub provider_used: String,
    pub model_used: String,
    pub failed_over: bool,
    pub attempts: usize,
}

/// Executes a bounded model or observation call across `chain` with explicit
/// health tracking and strict no-replay enforcement after action submission.
pub async fn execute_failover_call<T, F>(
    chain: &FailoverChain,
    tracker: &ProviderHealthTracker,
    replay_guard: &ActionReplayGuard,
    call: F,
) -> Result<FailoverOutcome<T>, ModelError>
where
    F: FnMut(FailoverTarget) -> BoxFuture<'static, Result<T, ModelError>>,
{
    execute_failover_call_at(chain, tracker, replay_guard, Instant::now(), call).await
}

/// Time-injectable variant of [`execute_failover_call`] for deterministic tests.
pub async fn execute_failover_call_at<T, F>(
    chain: &FailoverChain,
    tracker: &ProviderHealthTracker,
    replay_guard: &ActionReplayGuard,
    now: Instant,
    mut call: F,
) -> Result<FailoverOutcome<T>, ModelError>
where
    F: FnMut(FailoverTarget) -> BoxFuture<'static, Result<T, ModelError>>,
{
    if replay_guard.has_submitted_action() {
        return Err(ModelError::Unavailable(
            "Refusing to fail over after a desktop action was submitted".into(),
        ));
    }
    let candidates = chain.eligible_targets_at(tracker, now)?;
    if candidates.is_empty() {
        return Err(ModelError::Unavailable(
            "All configured providers are currently in cooldown".into(),
        ));
    }
    let mut attempts = 0usize;
    let mut last_err: Option<ModelError> = None;
    let mut previous: Option<FailoverTarget> = None;
    for target in candidates {
        if let Some(prev) = &previous {
            chain.check_transition(prev, &target)?;
        }
        if !tracker.try_claim_at(&target.name, now) {
            continue;
        }
        attempts += 1;
        match call(target.clone()).await {
            Ok(value) => {
                tracker.record_success_at(&target.name, now);
                return Ok(FailoverOutcome {
                    value,
                    provider_used: target.name,
                    model_used: target.model,
                    failed_over: attempts > 1,
                    attempts,
                });
            }
            Err(err) => {
                let redacted = redact_model_error(err);
                let kind = classify_model_error(&redacted);
                let summary = redact_error_summary(&redacted.to_string());
                let snap = tracker.record_failure_at(&target.name, kind, None, &summary, now);
                tracing::warn!(
                    target: "aries::models::failover",
                    provider = %target.name,
                    failure_kind = ?kind,
                    health_state = ?snap.state,
                    cooldown_ms = snap.cooldown_remaining.map(|d| d.as_millis() as u64),
                    error_summary = %summary,
                    "provider_attempt_failed"
                );
                if replay_guard.has_submitted_action() || !kind.is_failover_eligible() {
                    return Err(redacted);
                }
                previous = Some(target);
                last_err = Some(redacted);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        ModelError::Unavailable("All configured providers are currently unavailable".into())
    }))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ConsentFile {
    disclosed_providers: BTreeSet<String>,
}

/// Tracks which hosted providers the user has been notified about before
/// the very first screenshot is sent to them.
pub struct ScreenshotConsent {
    path: PathBuf,
    state: ConsentFile,
}

impl ScreenshotConsent {
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let state = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<ConsentFile>(&s).ok())
            .unwrap_or_default();
        Self { path, state }
    }

    pub fn default_path() -> Option<PathBuf> {
        crate::config::default_config_dir().map(|dir| dir.join("screenshot_consent.json"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns `Some(disclosure_message)` if this is the first screenshot going
    /// to a hosted provider that has not yet been acknowledged. Local providers
    /// always return `None`.
    pub fn disclosure_needed(
        &self,
        provider_name: &str,
        hosting: ProviderHosting,
    ) -> Option<String> {
        if hosting == ProviderHosting::Local {
            return None;
        }
        if self.state.disclosed_providers.contains(provider_name) {
            return None;
        }
        Some(format!(
            "First screenshot disclosure: Aries is about to send a screenshot to hosted provider '{provider_name}'. Continue?"
        ))
    }

    /// Records that the user has seen/accepted the screenshot disclosure for `provider_name`.
    pub fn acknowledge(&mut self, provider_name: &str) -> Result<(), ModelError> {
        self.state
            .disclosed_providers
            .insert(provider_name.to_owned());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| ModelError::Unavailable(format!("Cannot create consent dir: {e}")))?;
        }
        let body = serde_json::to_string_pretty(&self.state)
            .map_err(|e| ModelError::Unavailable(format!("Cannot serialize consent: {e}")))?;
        fs::write(&self.path, body)
            .map_err(|e| ModelError::Unavailable(format!("Cannot write consent file: {e}")))?;
        Ok(())
    }

    pub fn is_acknowledged(&self, provider_name: &str) -> bool {
        self.state.disclosed_providers.contains(provider_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_respects_retry_after_and_caps() {
        let policy = BackoffPolicy {
            max_retries: 3,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(2),
            ..Default::default()
        };
        assert_eq!(policy.delay_for(0, None), Duration::from_millis(100));
        assert_eq!(policy.delay_for(1, None), Duration::from_millis(200));
        assert_eq!(policy.delay_for(10, None), Duration::from_secs(2));
        assert_eq!(
            policy.delay_for(0, Some(Duration::from_secs(1))),
            Duration::from_secs(1)
        );
        assert_eq!(
            policy.delay_for(0, Some(Duration::from_secs(9))),
            Duration::from_secs(2)
        );
        assert_eq!(parse_retry_after("3"), Some(Duration::from_secs(3)));
    }

    #[test]
    fn local_to_cloud_failover_requires_consent() {
        let local = FailoverTarget {
            name: "ollama".into(),
            base_url: "http://127.0.0.1:11434".into(),
            model: "local".into(),
            hosting: ProviderHosting::Local,
        };
        let hosted = FailoverTarget {
            name: "gemini".into(),
            base_url: "https://generativelanguage.googleapis.com".into(),
            model: "gemini-3.8-flash".into(),
            hosting: ProviderHosting::Hosted,
        };

        let blocked = FailoverPolicy::new(local.clone()).with_secondary(hosted.clone());
        let err = blocked.permitted_secondary().unwrap_err();
        assert!(err.to_string().contains("without explicit consent"));

        let allowed = FailoverPolicy::new(local)
            .with_secondary(hosted.clone())
            .with_local_to_cloud_consent(true);
        assert_eq!(allowed.permitted_secondary().unwrap(), Some(&hosted));
    }

    #[test]
    fn screenshot_consent_prompts_once_for_hosted_and_never_for_local() {
        let dir = tempfile::tempdir().unwrap();
        let mut consent = ScreenshotConsent::load(dir.path().join("consent.json"));
        assert!(
            consent
                .disclosure_needed("ollama", ProviderHosting::Local)
                .is_none()
        );
        let msg = consent
            .disclosure_needed("gemini", ProviderHosting::Hosted)
            .expect("must disclose first screenshot");
        assert!(msg.contains("gemini"));

        consent.acknowledge("gemini").unwrap();
        let reloaded = ScreenshotConsent::load(dir.path().join("consent.json"));
        assert!(
            reloaded
                .disclosure_needed("gemini", ProviderHosting::Hosted)
                .is_none()
        );
    }

    #[test]
    fn health_tracker_handles_cooldown_half_open_and_recovery() {
        let t0 = Instant::now();
        let policy = HealthPolicy {
            failure_threshold: 1,
            base_cooldown: Duration::from_secs(5),
            max_cooldown: Duration::from_secs(20),
            quota_cooldown: Duration::from_secs(15),
        };
        let tracker = ProviderHealthTracker::new(policy);

        assert_eq!(tracker.state_at("p1", t0), ProviderHealthState::Healthy);
        assert!(tracker.try_claim_at("p1", t0));

        let snap = tracker.record_failure_at("p1", FailureKind::RateLimited, None, "HTTP 429", t0);
        assert_eq!(snap.state, ProviderHealthState::Cooldown);
        assert_eq!(snap.consecutive_failures, 1);
        assert_eq!(snap.cooldown_remaining, Some(Duration::from_secs(5)));
        assert!(!tracker.try_claim_at("p1", t0 + Duration::from_secs(4)));

        // After cooldown elapses, state transitions to HalfOpen and only one probe is claimed.
        let t_half = t0 + Duration::from_secs(5);
        assert_eq!(
            tracker.state_at("p1", t_half),
            ProviderHealthState::HalfOpen
        );
        assert!(tracker.try_claim_at("p1", t_half));
        assert!(!tracker.try_claim_at("p1", t_half));

        // Probe failure re-opens cooldown with doubled backoff.
        let snap2 = tracker.record_failure_at(
            "p1",
            FailureKind::TransientTransport,
            None,
            "HTTP 503",
            t_half,
        );
        assert_eq!(snap2.state, ProviderHealthState::Cooldown);
        assert_eq!(snap2.consecutive_failures, 2);
        assert_eq!(snap2.cooldown_remaining, Some(Duration::from_secs(10)));

        // After recovery probe succeeds, provider returns to Healthy.
        let t_recover = t_half + Duration::from_secs(10);
        assert!(tracker.try_claim_at("p1", t_recover));
        tracker.record_success_at("p1", t_recover);
        let healthy = tracker.snapshot_at("p1", t_recover);
        assert_eq!(healthy.state, ProviderHealthState::Healthy);
        assert_eq!(healthy.consecutive_failures, 0);
        assert!(healthy.last_error_summary.is_none());
    }

    #[test]
    fn error_and_health_summaries_redact_all_secrets() {
        let raw = "HTTP 429 quota exceeded x-api-key: FAKE_HDR_KEY_001 api_key=FAKE_QUERY_002 authorization: Bearer FAKE_BEARER_003 sk-FAKE_OPENAI_0045678901234567890 https://alice:FAKE_PASS@api.example.test/v1";
        let redacted = redact_error_summary(raw);
        for leaked in [
            "FAKE_HDR_KEY_001",
            "FAKE_QUERY_002",
            "FAKE_BEARER_003",
            "FAKE_OPENAI_0045678901234567890",
            "FAKE_PASS",
        ] {
            assert!(!redacted.contains(leaked), "leaked {leaked} in {redacted}");
        }
        assert!(redacted.contains("quota exceeded"), "lost hint: {redacted}");

        let tracker = ProviderHealthTracker::default();
        let snap =
            tracker.record_failure_at("p1", FailureKind::QuotaExhausted, None, raw, Instant::now());
        let summary = snap.last_error_summary.expect("summary recorded");
        assert!(!summary.contains("FAKE_HDR_KEY_001"));
        assert!(!summary.contains("FAKE_BEARER_003"));
        assert!(!summary.contains("FAKE_OPENAI_0045678901234567890"));
        assert!(!summary.contains("FAKE_PASS"));
    }

    #[test]
    fn classify_model_error_separates_quota_rate_transient_and_permanent() {
        assert_eq!(
            classify_model_error(&ModelError::Http {
                status: 429,
                message: "HTTP 429 quota exceeded".into()
            }),
            FailureKind::QuotaExhausted
        );
        assert_eq!(
            classify_model_error(&ModelError::Http {
                status: 429,
                message: "HTTP 429 rate_limit_exceeded".into()
            }),
            FailureKind::RateLimited
        );
        assert_eq!(
            classify_model_error(&ModelError::Http {
                status: 503,
                message: "service unavailable".into()
            }),
            FailureKind::TransientTransport
        );
        assert_eq!(
            classify_model_error(&ModelError::DeadlineExceeded),
            FailureKind::Timeout
        );
        assert_eq!(
            classify_model_error(&ModelError::Cancelled),
            FailureKind::Permanent
        );
        assert_eq!(
            classify_model_error(&ModelError::Http {
                status: 401,
                message: "unauthorized".into()
            }),
            FailureKind::Permanent
        );
    }

    #[tokio::test]
    async fn execute_failover_call_fails_over_and_refuses_replay_after_action() {
        let primary = FailoverTarget {
            name: "primary".into(),
            base_url: "https://a.example.test/v1".into(),
            model: "m1".into(),
            hosting: ProviderHosting::Hosted,
        };
        let secondary = FailoverTarget {
            name: "secondary".into(),
            base_url: "https://b.example.test/v1".into(),
            model: "m2".into(),
            hosting: ProviderHosting::Hosted,
        };
        let chain = FailoverChain::new(vec![primary, secondary]);
        let tracker = ProviderHealthTracker::default();
        let guard = ActionReplayGuard::new();

        // Quota/429 on primary fails over deterministically to secondary.
        let outcome = execute_failover_call(&chain, &tracker, &guard, |target| {
            Box::pin(async move {
                if target.name == "primary" {
                    Err(ModelError::Http {
                        status: 429,
                        message: "HTTP 429 quota exceeded x-api-key: FAKE_SECRET_999".into(),
                    })
                } else {
                    Ok("ok-from-secondary")
                }
            })
        })
        .await
        .unwrap();
        assert!(outcome.failed_over);
        assert_eq!(outcome.provider_used, "secondary");
        assert_eq!(outcome.attempts, 2);
        let p_snap = tracker.snapshot("primary");
        assert_eq!(p_snap.state, ProviderHealthState::Cooldown);
        assert!(
            !p_snap
                .last_error_summary
                .unwrap_or_default()
                .contains("FAKE_SECRET_999")
        );

        // Once an action has been submitted, failover/replay is strictly refused.
        let guard2 = ActionReplayGuard::new();
        guard2.mark_action_submitted();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_ref = calls.clone();
        let err = execute_failover_call(&chain, &ProviderHealthTracker::default(), &guard2, |_| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok("must-not-run") })
        })
        .await
        .unwrap_err();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(err.to_string().contains("action was submitted"));

        // Action submitted mid-attempt also blocks failing over to secondary.
        let guard3 = ActionReplayGuard::new();
        let guard3_in = guard3.clone();
        let attempts3 = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts3_in = attempts3.clone();
        let err3 = execute_failover_call::<&str, _>(
            &chain,
            &ProviderHealthTracker::default(),
            &guard3,
            |_| {
                let g = guard3_in.clone();
                let a = attempts3_in.clone();
                Box::pin(async move {
                    a.fetch_add(1, Ordering::SeqCst);
                    g.mark_action_submitted();
                    Err(ModelError::Transport("socket reset".into()))
                })
            },
        )
        .await
        .unwrap_err();
        assert_eq!(attempts3.load(Ordering::SeqCst), 1);
        assert!(err3.to_string().contains("socket reset"));
    }
}
