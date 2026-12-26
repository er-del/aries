//! Typed host-agent delegation contract for Aries (`consult_host_agent`).
//!
//! Keeps round-trips compact and low-latency while preserving every Aries
//! safety invariant: generation fencing, stale-observation rejection, strict
//! deadline budgets, permission gating, and local human confirmation.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Default latency budget for a delegated host-agent round-trip (ms).
pub const DEFAULT_DEADLINE_MS: u64 = 15_000;
/// Minimum allowed delegation latency budget (ms).
pub const MIN_DEADLINE_MS: u64 = 100;
/// Maximum allowed delegation latency budget (ms).
pub const MAX_DEADLINE_MS: u64 = 60_000;
/// Maximum number of action steps allowed in a single delegated `action_plan`.
pub const MAX_PLAN_STEPS: usize = 8;

/// Clear fallback/error codes returned to Aries so callers recover cleanly
/// without hanging held inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationErrorCode {
    /// Latency budget (`deadline_ms`) expired before completion.
    Timeout,
    /// Session/host cannot accept or execute delegated work right now.
    HostUnavailable,
    /// Session, generation, scene revision, or observation handle is stale.
    StaleObservation,
    /// Refused by Aries's permission gate, hard blocks, or own-window guard.
    PolicyDenied,
    /// Action paused cleanly for local human confirmation in Ask mode.
    ReviewRequired,
    /// Malformed request or disallowed field (e.g., `confirm: true`).
    InvalidRequest,
}

impl DelegationErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::HostUnavailable => "host_unavailable",
            Self::StaleObservation => "stale_observation",
            Self::PolicyDenied => "policy_denied",
            Self::ReviewRequired => "review_required",
            Self::InvalidRequest => "invalid_request",
        }
    }
}

/// Optional reference to an already-captured observation handle so the host
/// can skip redundant screenshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRef {
    pub observation_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<String>,
}

/// Hints guiding whether the host model should use a fast single-step path or
/// consult vision / UI-grounding sub-agents.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingHints {
    #[serde(default)]
    pub needs_vision: bool,
    #[serde(default)]
    pub needs_ui_grounding: bool,
    #[serde(default = "default_true")]
    pub allow_subagents: bool,
}

fn default_true() -> bool {
    true
}

/// Compact routing decision returned to the host model alongside a delegation
/// request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingDecision {
    /// One of `"fast_path"`, `"single_agent"`, or `"multi_agent"`.
    pub strategy: &'static str,
    pub needs_vision: bool,
    pub needs_ui_grounding: bool,
    pub allow_subagents: bool,
    pub recommended_agents: Vec<&'static str>,
}

/// Decide the host-side routing strategy. When `fast_path` is true, multi-agent
/// fan-out is explicitly skipped so simple commands execute immediately.
pub fn plan_routing(fast_path: bool, hints: &RoutingHints) -> RoutingDecision {
    if fast_path {
        return RoutingDecision {
            strategy: "fast_path",
            needs_vision: false,
            needs_ui_grounding: false,
            allow_subagents: false,
            recommended_agents: Vec::new(),
        };
    }
    let mut recommended_agents = Vec::new();
    if hints.allow_subagents {
        if hints.needs_vision {
            recommended_agents.push("vision_agent");
        }
        if hints.needs_ui_grounding {
            recommended_agents.push("ui_grounding_agent");
        }
    }
    let strategy = if recommended_agents.is_empty() {
        "single_agent"
    } else {
        "multi_agent"
    };
    RoutingDecision {
        strategy,
        needs_vision: hints.needs_vision,
        needs_ui_grounding: hints.needs_ui_grounding,
        allow_subagents: hints.allow_subagents,
        recommended_agents,
    }
}

/// Validate and clamp-check the caller's latency budget.
pub fn validate_deadline_ms(raw: Option<u64>) -> Result<u64, String> {
    let ms = raw.unwrap_or(DEFAULT_DEADLINE_MS);
    if !(MIN_DEADLINE_MS..=MAX_DEADLINE_MS).contains(&ms) {
        return Err(format!(
            "deadline_ms must be between {MIN_DEADLINE_MS} and {MAX_DEADLINE_MS}"
        ));
    }
    Ok(ms)
}

/// Single step in a delegated `action_plan`. Uses the same JSON shape as
/// `desktop_act` (`action` or `update`) and forbids approval/mode override fields.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegatedStep {
    #[serde(default)]
    pub action: Option<Value>,
    #[serde(default)]
    pub update: Option<Value>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub coordinates: Option<Value>,
    #[serde(default)]
    pub post_action: Option<String>,
    #[serde(default)]
    pub return_observation: Option<bool>,
}

/// Typed reply from the host model back to Aries.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DelegationResponse {
    /// Concrete action plan to execute step-by-step through Aries's guarded
    /// runtime (`Dispatcher::act`).
    ActionPlan {
        steps: Vec<DelegatedStep>,
        #[serde(default)]
        summary: Option<String>,
        #[serde(default)]
        used_agents: Vec<String>,
    },
    /// Read-only answer requiring zero desktop input.
    Answer {
        text: String,
        #[serde(default)]
        used_agents: Vec<String>,
    },
    /// Pause and ask the user for clarification without sending desktop input.
    Clarify {
        question: String,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        used_agents: Vec<String>,
    },
}

/// Structured delegation error JSON payload.
pub fn delegation_error_payload(code: DelegationErrorCode, message: impl Into<String>) -> Value {
    delegation_error_payload_at(code, None, message)
}

/// Structured delegation error JSON payload carrying the failing step index.
pub fn delegation_error_payload_at(
    code: DelegationErrorCode,
    step: Option<usize>,
    message: impl Into<String>,
) -> Value {
    let mut obj = json!({
        "status": "error",
        "code": code.as_str(),
        "message": message.into(),
        "held_inputs_released": true,
    });
    if let Some(idx) = step {
        obj["step"] = json!(idx);
    }
    obj
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_skips_multi_agent_fan_out() {
        let hints = RoutingHints {
            needs_vision: true,
            needs_ui_grounding: true,
            allow_subagents: true,
        };
        let decision = plan_routing(true, &hints);
        assert_eq!(decision.strategy, "fast_path");
        assert!(!decision.allow_subagents);
        assert!(decision.recommended_agents.is_empty());
    }

    #[test]
    fn routing_selects_vision_and_ui_agents_when_allowed() {
        let hints = RoutingHints {
            needs_vision: true,
            needs_ui_grounding: true,
            allow_subagents: true,
        };
        let decision = plan_routing(false, &hints);
        assert_eq!(decision.strategy, "multi_agent");
        assert_eq!(
            decision.recommended_agents,
            vec!["vision_agent", "ui_grounding_agent"]
        );

        let no_sub = RoutingHints {
            needs_vision: true,
            needs_ui_grounding: false,
            allow_subagents: false,
        };
        assert_eq!(plan_routing(false, &no_sub).strategy, "single_agent");
    }

    #[test]
    fn deadline_validation_enforces_bounds() {
        assert_eq!(validate_deadline_ms(None).unwrap(), DEFAULT_DEADLINE_MS);
        assert_eq!(validate_deadline_ms(Some(500)).unwrap(), 500);
        assert!(validate_deadline_ms(Some(10)).is_err());
        assert!(validate_deadline_ms(Some(120_000)).is_err());
    }

    #[test]
    fn response_rejects_unknown_confirmation_or_mode_fields() {
        let with_confirm = json!({
            "kind": "action_plan",
            "confirm": true,
            "steps": [{"action": {"wait": {"secs": 0, "nanos": 1}}}]
        });
        assert!(serde_json::from_value::<DelegationResponse>(with_confirm).is_err());

        let with_mode = json!({
            "kind": "answer",
            "text": "ok",
            "permission_mode": "full"
        });
        assert!(serde_json::from_value::<DelegationResponse>(with_mode).is_err());

        let valid_clarify = json!({
            "kind": "clarify",
            "question": "Which tab should I close?"
        });
        assert!(serde_json::from_value::<DelegationResponse>(valid_clarify).is_ok());
    }
}
