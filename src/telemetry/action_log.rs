//! Local append-only action log with automatic sensitive-field redaction.

use serde::{Deserialize, Serialize};

use crate::control::{
    Action, ActionBlockStep, Update,
    permission::{ActionSource, PermissionMode, RiskCategory},
};
use crate::models::Target;

/// Outcome of an action, mode-change attempt, or stop/takeover event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionOutcome {
    WaitingConfirmation,
    Allowed,
    Dispatched,
    Verified,
    AppliedUnverified,
    Blocked,
    Cancelled,
    Failed,
    Stopped,
    ModeChanged,
    ModeBlocked,
    Takeover,
}

/// One row written to `action_log-YYYY-MM-DD.jsonl` under `%LOCALAPPDATA%\Aries`.
/// Typed text for sensitive/password fields is never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionLogRecord {
    pub timestamp_ms: u64,
    pub session_id: String,
    pub source: ActionSource,
    pub permission_mode: PermissionMode,
    pub action_kind: String,
    pub target_summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_category: Option<RiskCategory>,
    pub outcome: ActionOutcome,
    #[serde(default)]
    pub sensitive_redacted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Scrub common credential/token patterns before writing free-form strings to disk.
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_owned();
    for prefix in [
        "sk-",
        "sk_",
        "rk-",
        "AIza",
        "AKIA",
        "ASIA",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "Bearer ",
        "bearer ",
    ] {
        while let Some(pos) = out.find(prefix) {
            let start = pos + prefix.len();
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
                .map_or(out.len(), |offset| start + offset);
            if end == start {
                break;
            }
            out.replace_range(pos..end, "[redacted]");
        }
    }
    out
}

/// Build `(action_kind, target_summary, sensitive_redacted)` for an `Update`.
/// When `sensitive` is true (e.g. password/protected entry or Credentials risk),
/// typed text and pasted payloads are never logged.
pub fn summarize_update(update: &Update, sensitive: bool) -> (String, String, bool) {
    let redact_text = |text: &str| {
        if sensitive {
            (
                format!("[redacted sensitive input] ({} chars)", text.chars().count()),
                true,
            )
        } else {
            let cleaned = redact_secrets(text);
            let redacted = cleaned != text;
            let clipped: String = cleaned.chars().take(120).collect();
            (clipped, redacted)
        }
    };
    let target_desc = |target: &Target| match target {
        Target::Point(p) => format!("point({:.2},{:.2})", p.x, p.y),
        Target::Node(id) => format!("node#{id}"),
        Target::Query(q) => {
            if sensitive {
                "[redacted target]".into()
            } else {
                redact_secrets(&q.chars().take(80).collect::<String>())
            }
        }
    };
    match update {
        Update::Ready(action) => match action {
            Action::Move { target } => ("move".into(), target_desc(target), false),
            Action::Click {
                target,
                button,
                count,
            } => (
                if *count >= 2 { "double_click" } else { "click" }.into(),
                format!("{button:?} {}", target_desc(target)),
                false,
            ),
            Action::Drag { from, to } => (
                "drag".into(),
                format!("{} -> {}", target_desc(from), target_desc(to)),
                false,
            ),
            Action::Scroll { target, delta } => (
                "scroll".into(),
                format!("delta={delta} {}", target_desc(target)),
                false,
            ),
            Action::Key { chord } => {
                if sensitive {
                    ("key".into(), "[redacted key]".into(), true)
                } else {
                    ("key".into(), chord.join("+"), false)
                }
            }
            Action::Text(text) => {
                let (summary, redacted) = redact_text(text);
                ("text".into(), summary, redacted)
            }
            Action::Wait(d) => ("wait".into(), format!("{}ms", d.as_millis()), false),
            Action::Stop => ("stop".into(), "stop".into(), false),
            Action::Inspect { target } => (
                "inspect".into(),
                target.as_ref().map(target_desc).unwrap_or_default(),
                false,
            ),
            _ => ("overlay".into(), "annotation".into(), false),
        },
        Update::SemanticAction {
            intent, target, ..
        } => {
            let (summary, redacted) = if sensitive && intent.eq_ignore_ascii_case("clipboard_paste")
            {
                (
                    format!(
                        "[redacted sensitive paste] ({} chars)",
                        target.chars().count()
                    ),
                    true,
                )
            } else {
                let cleaned = redact_secrets(&target.chars().take(120).collect::<String>());
                let changed = cleaned != *target;
                (cleaned, changed)
            };
            (intent.clone(), summary, redacted)
        }
        Update::Block(block) => {
            let first = block.steps().first().map(|s| match s {
                ActionBlockStep::Click { .. } => "click",
                ActionBlockStep::TypeText { .. } => "text",
                ActionBlockStep::PressKey { .. } => "key",
                _ => "step",
            });
            (
                "block".into(),
                format!(
                    "{} steps (first: {})",
                    block.steps().len(),
                    first.unwrap_or("none")
                ),
                sensitive,
            )
        }
        Update::StillExport => ("still_export".into(), "screenshot".into(), false),
        _ => ("control".into(), String::new(), false),
    }
}

pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_text_and_keys_are_never_logged() {
        let text = Update::Ready(Action::Text("super-secret-password".into()));
        let (kind, summary, redacted) = summarize_update(&text, true);
        assert_eq!(kind, "text");
        assert!(redacted);
        assert!(!summary.contains("super-secret-password"));
        assert!(summary.contains("redacted sensitive input"));

        let key = Update::Ready(Action::Key {
            chord: vec!["s".into()],
        });
        let (_, key_summary, key_redacted) = summarize_update(&key, true);
        assert!(key_redacted);
        assert!(!key_summary.contains('s') || key_summary.contains("[redacted key]"));
    }

    #[test]
    fn token_patterns_are_scrubbed_from_non_sensitive_summaries() {
        let text = Update::Ready(Action::Text("use sk-1234567890abcdef please".into()));
        let (_, summary, redacted) = summarize_update(&text, false);
        assert!(redacted);
        assert!(!summary.contains("sk-1234567890abcdef"));
        assert!(summary.contains("[redacted]"));
    }
}
