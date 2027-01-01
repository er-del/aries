//! Pure rules for reasoning effort, thinking-aware token budgets, and Anthropic
//! beta headers.
//!
//! Adapted from Benson's `TurnReasoningPolicy.cs` and `OnScreenLabelSearch.cs`
//! (MIT, Copyright (c) 2026 Kenvero).
// Policy helpers staged for turn-level orchestration in chat/control callers.
#![allow(dead_code)]

use reqwest::RequestBuilder;
use serde_json::Value;

/// Beta header enabling Anthropic interleaved thinking.
pub(crate) const INTERLEAVED_THINKING_BETA: &str = "interleaved-thinking-2025-05-14";

/// Beta header for per-message effort (an effort-only `system` message inside `messages`).
pub(crate) const PER_MESSAGE_EFFORT_BETA: &str = "mid-conversation-output-config-2026-07-01";

/// Mid-task reminder when a reply contains plain text without an Aries tool call.
pub(crate) const TOOL_CALL_NUDGE: &str = "Your last reply was plain text with no tool call, so nothing ran. Call `action_block` (or the appropriate Aries tool) now to continue, or reply directly with your final answer if the task is done.";

/// Reminder sent after a response is truncated at `max_tokens`.
pub(crate) const CUT_OFF_NOTE: &str = "Your last reply was longer than one reply can be. It was cut off, and nothing after the cut was done. Reply again and keep it short. Write a long text or script in parts, one in each reply.";

/// Reminder sent when an `action_block` tool call contains no steps to run.
pub(crate) const NO_STEPS_NOTE: &str = "Your last reply had no steps in `action_block`, so nothing has been done. Send the steps now, or tell the user why there is nothing to do.";

pub(crate) const PLAIN_WORDS: usize = 25;
pub(crate) const PLAIN_LOOKS: usize = 4;

const REJECT_FORCED_TOOL_FAMILIES: &[&str] = &[
    "sonnet-5-5",
    "sonnet-5.5",
    "sonnet-5-6",
    "sonnet-5.6",
    "opus-5-5",
    "opus-5.5",
    "opus-5-6",
    "opus-5.6",
    "fable-5-1",
    "fable-5.1",
    "fable-5-2",
    "fable-5.2",
    "mythos-5-1",
    "mythos-5.1",
    "mythos-5-2",
    "mythos-5.2",
];

const PER_MESSAGE_EFFORT_FAMILIES: &[&str] = &[
    "haiku-5-5",
    "haiku-5.5",
    "sonnet-5-5",
    "sonnet-5.5",
    "sonnet-5-6",
    "sonnet-5.6",
    "opus-5-5",
    "opus-5.5",
    "opus-5-6",
    "opus-5.6",
    "fable-5-1",
    "fable-5.1",
    "fable-5-2",
    "fable-5.2",
    "mythos-5-1",
    "mythos-5.1",
    "mythos-5-2",
    "mythos-5.2",
];

const SELF_THINKING_FAMILIES: &[&[u8]] = &[b"haiku-", b"sonnet-", b"opus-", b"fable-", b"mythos-"];

const EFFORT_ORDER: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Normalized reasoning effort tier ordered from fastest to most thorough.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TurnEffort {
    #[default]
    Lowest,
    Low,
    Medium,
    High,
    Max,
}

impl TurnEffort {
    pub(crate) fn from_token(token: &str) -> Self {
        match token.trim().to_ascii_lowercase().as_str() {
            "lowest" | "minimal" | "none" => Self::Lowest,
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" | "max" => Self::Max,
            _ => Self::Lowest,
        }
    }

    pub(crate) fn as_anthropic_str(self) -> &'static str {
        match self {
            Self::Lowest | Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Max => "max",
        }
    }

    /// Returns the configured effort, escalated to at least `Medium` when something went wrong.
    pub(crate) fn resolve(self, had_trouble: bool) -> Self {
        if had_trouble && self < Self::Medium {
            Self::Medium
        } else {
            self
        }
    }
}

/// Models documented to return HTTP 400 for `tool_choice` of type `tool` or `any`.
pub(crate) fn rejects_forced_tool_choice(model_id: &str) -> bool {
    let m = model_id.trim().to_ascii_lowercase();
    REJECT_FORCED_TOOL_FAMILIES
        .iter()
        .any(|fam| m.contains(fam))
}

/// Models documented to accept a per-message `output_config.effort`.
pub(crate) fn supports_per_message_effort(model_id: &str) -> bool {
    let m = model_id.trim().to_ascii_lowercase();
    if PER_MESSAGE_EFFORT_FAMILIES
        .iter()
        .any(|fam| m.contains(fam))
    {
        return true;
    }
    // Claude Opus 5 (Opus 5.5 and 5.6 are handled above; 4.x models do not support it).
    m.ends_with("opus-5")
}

/// Ordered index for effort tokens (`low` = 0, `medium` = 1, `high` = 2, `xhigh` = 3, `max` = 4).
pub(crate) fn effort_rank(token: &str) -> usize {
    let low = token.trim().to_ascii_lowercase();
    EFFORT_ORDER
        .iter()
        .position(|&level| level == low)
        .unwrap_or(0)
}

/// Claude 5 and later think briefly on their own unless a tool call is forced.
///
/// Matches `(?:haiku|sonnet|opus|fable|mythos)-(\d{1,2})(?!\d)` case-insensitively
/// without pulling in a regex dependency, returning true when the first match is >= 5.
pub(crate) fn thinks_by_itself(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for i in 0..bytes.len() {
        let Some(fam) = SELF_THINKING_FAMILIES
            .iter()
            .find(|fam| bytes[i..].starts_with(fam))
        else {
            continue;
        };
        let rest = &bytes[i + fam.len()..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 1 || digits == 2 {
            let mut generation = 0u32;
            for &b in &rest[..digits] {
                generation = generation * 10 + u32::from(b - b'0');
            }
            return generation >= 5;
        }
    }
    false
}

fn is_unspaced_script(c: char) -> bool {
    matches!(
        c,
        '\u{0E00}'..='\u{0EFF}' // Thai and Lao
            | '\u{3040}'..='\u{30FF}' // Hiragana and Katakana
            | '\u{3400}'..='\u{9FFF}' // CJK Unified Ideographs and Extension A
    )
}

/// Counts words in `text`, counting two characters of unspaced scripts as one word.
pub(crate) fn word_count(text: &str) -> usize {
    let mut words = 0usize;
    let mut unspaced = 0usize;
    let mut in_word = false;
    for c in text.chars() {
        if is_unspaced_script(c) {
            unspaced += 1;
            in_word = false;
        } else if c.is_alphanumeric() {
            if !in_word {
                words += 1;
            }
            in_word = true;
        } else if c.is_whitespace() {
            in_word = false;
        }
    }
    words + unspaced.div_ceil(2)
}

/// Whether the model should act immediately on a short, early turn without thinking first.
pub(crate) fn acts_at_once(request: &str, look: usize) -> bool {
    look <= PLAIN_LOOKS && word_count(request) <= PLAIN_WORDS
}

/// Effort levels where a forced tool call would discard thinking requested by the user.
pub(crate) fn effort_allows_thinking(token: &str) -> bool {
    effort_rank(token) >= effort_rank("medium")
}

/// Whether the request should use `tool_choice: auto` instead of a forced tool call.
pub(crate) fn should_use_auto_tool_choice(
    model_id: &str,
    effective_effort: &str,
    forced_auto: bool,
    server_web_search: bool,
    acts_at_once: bool,
) -> bool {
    forced_auto
        || server_web_search
        || rejects_forced_tool_choice(model_id)
        || (thinks_by_itself(model_id) && !acts_at_once)
        || effort_allows_thinking(effective_effort)
}

/// `max_tokens` for one Anthropic request.
///
/// Thinking tokens count toward the limit, so thinking-enabled turns reserve room for them:
/// `4096` non-thinking, `8192` low/minimal/unknown, `16384` medium, `32000` high+.
/// (Note: Benson's `TurnReasoningPolicy.cs` mapped ranks `0 | 1 => 8192, 2 => 16384, _ => 32000`;
/// Aries assigns `medium` its own `16384` tier and `high+` `32000`.)
pub(crate) fn anthropic_max_tokens(effort: &str, thinking_possible: bool) -> u32 {
    if !thinking_possible {
        return 4096;
    }
    match effort_rank(effort) {
        0 => 8192,
        1 => 16384,
        _ => 32000,
    }
}

/// Suppresses thinking on plain early turns (`acts_at_once`) while preserving explicit
/// thinking budgets on longer or multi-look tasks.
pub(crate) fn effective_thinking_budget(
    profile_budget: Option<u32>,
    request: &str,
    look: usize,
) -> Option<u32> {
    if acts_at_once(request, look) {
        None
    } else {
        profile_budget
    }
}

/// Mid-task, a reply with no tool call gets one nudge before being accepted as the final answer.
pub(crate) fn should_nudge_for_tool_call(
    replied_without_tool: bool,
    turn: usize,
    nudges_so_far: usize,
) -> bool {
    replied_without_tool && turn >= 2 && nudges_so_far < 1
}

/// Returns true when `body["messages"]` contains an effort-only `system` message with `output_config`.
pub(crate) fn has_per_message_effort_marker(body: &Value) -> bool {
    body["messages"].as_array().is_some_and(|messages| {
        messages.iter().any(|msg| {
            msg["role"].as_str() == Some("system")
                && msg.get("output_config").is_some_and(|v| !v.is_null())
        })
    })
}

/// Builds a single comma-separated `anthropic-beta` header value without overwriting or duplicating flags.
pub(crate) fn anthropic_beta_header(
    include_interleaved_thinking: bool,
    model_id: Option<&str>,
    per_message_effort: bool,
) -> Option<String> {
    let include_effort = per_message_effort && model_id.is_some_and(supports_per_message_effort);
    match (include_interleaved_thinking, include_effort) {
        (true, true) => Some(format!(
            "{INTERLEAVED_THINKING_BETA},{PER_MESSAGE_EFFORT_BETA}"
        )),
        (true, false) => Some(INTERLEAVED_THINKING_BETA.to_owned()),
        (false, true) => Some(PER_MESSAGE_EFFORT_BETA.to_owned()),
        (false, false) => None,
    }
}

/// Applies the combined `anthropic-beta` header once for a request that may need
/// interleaved thinking and/or per-message effort.
pub(crate) fn apply_per_message_effort_header(
    request: RequestBuilder,
    model_id: &str,
    effort: &str,
    include_interleaved_thinking: bool,
) -> RequestBuilder {
    let wants_effort = !effort.trim().is_empty() && supports_per_message_effort(model_id);
    if let Some(beta) =
        anthropic_beta_header(include_interleaved_thinking, Some(model_id), wants_effort)
    {
        request.header("anthropic-beta", beta)
    } else {
        request
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_forced_tool_choice_matches_documented_families() {
        for model in [
            "claude-sonnet-5-5",
            "claude-sonnet-5.6",
            "CLAUDE-OPUS-5-5-20260701",
            "opus-5.6",
            "fable-5-1",
            "fable-5.2",
            "mythos-5-1",
            "mythos-5.2",
        ] {
            assert!(
                rejects_forced_tool_choice(model),
                "expected reject for {model}"
            );
        }
        for model in [
            "claude-haiku-5-5",
            "claude-opus-5",
            "claude-sonnet-4-5",
            "claude-opus-4-6",
            "gpt-5",
            "",
        ] {
            assert!(
                !rejects_forced_tool_choice(model),
                "expected allow for {model}"
            );
        }
    }

    #[test]
    fn supports_per_message_effort_matches_families_and_bare_opus_5() {
        for model in [
            "claude-haiku-5-5",
            "haiku-5.5",
            "claude-sonnet-5-5",
            "claude-sonnet-5.6",
            "claude-opus-5-5",
            "claude-opus-5.6",
            "claude-fable-5-1",
            "claude-fable-5.2",
            "claude-mythos-5-1",
            "claude-mythos-5.2",
            "claude-opus-5",
            "anthropic/claude-opus-5",
            "  CLAUDE-OPUS-5  ",
        ] {
            assert!(
                supports_per_message_effort(model),
                "expected support for {model}"
            );
        }
        for model in [
            "claude-opus-5-0",
            "claude-opus-5-20260101",
            "claude-sonnet-4-5",
            "claude-opus-4-6",
            "claude-haiku-4-5",
            "gpt-5",
            "",
        ] {
            assert!(
                !supports_per_message_effort(model),
                "expected no support for {model}"
            );
        }
    }

    #[test]
    fn effort_rank_and_allows_thinking() {
        assert_eq!(effort_rank(""), 0);
        assert_eq!(effort_rank("minimal"), 0);
        assert_eq!(effort_rank("lowest"), 0);
        assert_eq!(effort_rank("unknown"), 0);
        assert_eq!(effort_rank("low"), 0);
        assert_eq!(effort_rank(" LOW "), 0);
        assert_eq!(effort_rank("medium"), 1);
        assert_eq!(effort_rank("high"), 2);
        assert_eq!(effort_rank("xhigh"), 3);
        assert_eq!(effort_rank("MAX"), 4);

        for token in ["", "minimal", "lowest", "low", "unknown"] {
            assert!(
                !effort_allows_thinking(token),
                "unexpected thinking for {token}"
            );
        }
        for token in ["medium", "high", "xhigh", "max"] {
            assert!(
                effort_allows_thinking(token),
                "expected thinking for {token}"
            );
        }
    }

    #[test]
    fn thinks_by_itself_parses_generations_without_regex() {
        for model in [
            "claude-haiku-5",
            "claude-sonnet-5-5",
            "claude-opus-5.6",
            "claude-fable-5-1",
            "claude-mythos-5-2",
            "CLAUDE-OPUS-5",
            "claude-opus-05",
            "claude-opus-10-0",
            "opus-5-vs-sonnet-4",
            "café-opus-5",
        ] {
            assert!(
                thinks_by_itself(model),
                "expected self-thinking for {model}"
            );
        }
        for model in [
            "claude-sonnet-4-20250514",
            "claude-opus-4-5-20251101",
            "claude-haiku-4-5",
            "claude-opus-04",
            "claude-opus-",
            "claude-opus-x5",
            "claude-opus-100",
            "sonnet-4-vs-opus-5",
            "gpt-5",
            "",
        ] {
            assert!(
                !thinks_by_itself(model),
                "expected no self-thinking for {model}"
            );
        }
    }

    #[test]
    fn word_count_handles_spaced_punctuation_and_unspaced_scripts() {
        assert_eq!(word_count(""), 0);
        assert_eq!(word_count("   \t\n  "), 0);
        assert_eq!(word_count("open notepad"), 2);
        assert_eq!(word_count("don't close it"), 3);
        assert_eq!(word_count("a, b; c."), 3);
        assert_eq!(word_count("打开"), 1);
        assert_eq!(word_count("打开记"), 2);
        assert_eq!(word_count("打开记事本"), 3);
        assert_eq!(word_count("あいうえ"), 2);
        assert_eq!(word_count("สวั"), 2);
        assert_eq!(word_count("open 打开 notepad"), 3);
    }

    #[test]
    fn acts_at_once_checks_word_and_look_thresholds() {
        let twenty_five = vec!["word"; PLAIN_WORDS].join(" ");
        let twenty_six = vec!["word"; PLAIN_WORDS + 1].join(" ");
        assert!(acts_at_once("open notepad", 0));
        assert!(acts_at_once(&twenty_five, PLAIN_LOOKS));
        assert!(!acts_at_once(&twenty_five, PLAIN_LOOKS + 1));
        assert!(!acts_at_once(&twenty_six, 1));
    }

    #[test]
    fn should_use_auto_tool_choice_covers_every_branch() {
        assert!(!should_use_auto_tool_choice(
            "claude-sonnet-4-5",
            "low",
            false,
            false,
            true
        ));
        assert!(should_use_auto_tool_choice(
            "claude-sonnet-4-5",
            "low",
            true,
            false,
            true
        ));
        assert!(should_use_auto_tool_choice(
            "claude-sonnet-4-5",
            "low",
            false,
            true,
            true
        ));
        assert!(should_use_auto_tool_choice(
            "claude-sonnet-5-5",
            "low",
            false,
            false,
            true
        ));
        assert!(!should_use_auto_tool_choice(
            "claude-opus-5",
            "low",
            false,
            false,
            true
        ));
        assert!(should_use_auto_tool_choice(
            "claude-opus-5",
            "low",
            false,
            false,
            false
        ));
        assert!(should_use_auto_tool_choice(
            "claude-sonnet-4-5",
            "medium",
            false,
            false,
            true
        ));
    }

    #[test]
    fn anthropic_max_tokens_matches_spec_tiers() {
        for effort in ["", "minimal", "low", "medium", "high", "xhigh", "max"] {
            assert_eq!(anthropic_max_tokens(effort, false), 4096);
        }
        assert_eq!(anthropic_max_tokens("", true), 8192);
        assert_eq!(anthropic_max_tokens("minimal", true), 8192);
        assert_eq!(anthropic_max_tokens("low", true), 8192);
        assert_eq!(anthropic_max_tokens("unknown", true), 8192);
        assert_eq!(anthropic_max_tokens("medium", true), 16384);
        assert_eq!(anthropic_max_tokens("high", true), 32000);
        assert_eq!(anthropic_max_tokens("xhigh", true), 32000);
        assert_eq!(anthropic_max_tokens("max", true), 32000);
    }

    #[test]
    fn effective_thinking_budget_suppresses_plain_early_turns() {
        let twenty_six = vec!["word"; PLAIN_WORDS + 1].join(" ");
        assert_eq!(effective_thinking_budget(None, &twenty_six, 10), None);
        assert_eq!(
            effective_thinking_budget(Some(2048), "open notepad", 1),
            None
        );
        assert_eq!(
            effective_thinking_budget(Some(2048), "open notepad", PLAIN_LOOKS),
            None
        );
        assert_eq!(
            effective_thinking_budget(Some(2048), "open notepad", PLAIN_LOOKS + 1),
            Some(2048)
        );
        assert_eq!(
            effective_thinking_budget(Some(2048), &twenty_six, 1),
            Some(2048)
        );
    }

    #[test]
    fn turn_effort_and_nudge_helpers() {
        assert_eq!(TurnEffort::from_token("minimal"), TurnEffort::Lowest);
        assert_eq!(TurnEffort::from_token("low"), TurnEffort::Low);
        assert_eq!(TurnEffort::from_token("medium"), TurnEffort::Medium);
        assert_eq!(TurnEffort::from_token("high"), TurnEffort::High);
        assert_eq!(TurnEffort::from_token("xhigh"), TurnEffort::Max);
        assert_eq!(TurnEffort::from_token("max"), TurnEffort::Max);
        assert_eq!(TurnEffort::from_token("bogus"), TurnEffort::Lowest);

        assert_eq!(TurnEffort::Lowest.as_anthropic_str(), "low");
        assert_eq!(TurnEffort::Low.as_anthropic_str(), "low");
        assert_eq!(TurnEffort::Medium.as_anthropic_str(), "medium");
        assert_eq!(TurnEffort::High.as_anthropic_str(), "high");
        assert_eq!(TurnEffort::Max.as_anthropic_str(), "max");

        assert_eq!(TurnEffort::Lowest.resolve(false), TurnEffort::Lowest);
        assert_eq!(TurnEffort::Lowest.resolve(true), TurnEffort::Medium);
        assert_eq!(TurnEffort::Low.resolve(true), TurnEffort::Medium);
        assert_eq!(TurnEffort::Medium.resolve(true), TurnEffort::Medium);
        assert_eq!(TurnEffort::High.resolve(true), TurnEffort::High);
        assert_eq!(TurnEffort::Max.resolve(true), TurnEffort::Max);

        assert!(should_nudge_for_tool_call(true, 2, 0));
        assert!(!should_nudge_for_tool_call(true, 1, 0));
        assert!(!should_nudge_for_tool_call(true, 2, 1));
        assert!(!should_nudge_for_tool_call(false, 2, 0));
    }

    #[test]
    fn anthropic_beta_header_and_apply_helper_combine_without_overwriting() {
        let combined = format!("{INTERLEAVED_THINKING_BETA},{PER_MESSAGE_EFFORT_BETA}");
        assert_eq!(
            anthropic_beta_header(true, Some("claude-opus-5-5"), true).as_deref(),
            Some(combined.as_str())
        );
        assert_eq!(
            anthropic_beta_header(true, Some("claude-sonnet-4-5"), true).as_deref(),
            Some(INTERLEAVED_THINKING_BETA)
        );
        assert_eq!(
            anthropic_beta_header(false, Some("claude-opus-5-5"), true).as_deref(),
            Some(PER_MESSAGE_EFFORT_BETA)
        );
        assert_eq!(
            anthropic_beta_header(false, Some("claude-sonnet-4-5"), true),
            None
        );
        assert_eq!(
            anthropic_beta_header(false, Some("claude-opus-5-5"), false),
            None
        );
        assert_eq!(
            anthropic_beta_header(true, None, true).as_deref(),
            Some(INTERLEAVED_THINKING_BETA)
        );

        assert!(has_per_message_effort_marker(&json!({
            "messages": [{"role": "system", "output_config": {"effort": "high"}}]
        })));
        assert!(!has_per_message_effort_marker(&json!({
            "messages": [{"role": "system", "output_config": null}]
        })));
        assert!(!has_per_message_effort_marker(&json!({
            "messages": [{"role": "system", "content": "hi"}]
        })));
        assert!(!has_per_message_effort_marker(&json!({
            "messages": [{"role": "user", "output_config": {"effort": "high"}}]
        })));
        assert!(!has_per_message_effort_marker(&json!({})));

        let client = reqwest::Client::new();
        let req = apply_per_message_effort_header(
            client.post("https://example.com/messages"),
            "claude-opus-5-5",
            "medium",
            true,
        )
        .build()
        .unwrap();
        let values: Vec<_> = req.headers().get_all("anthropic-beta").iter().collect();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].to_str().unwrap(), combined);

        let req_ws = apply_per_message_effort_header(
            client.post("https://example.com/messages"),
            "claude-opus-5-5",
            "   ",
            true,
        )
        .build()
        .unwrap();
        assert_eq!(
            req_ws
                .headers()
                .get("anthropic-beta")
                .unwrap()
                .to_str()
                .unwrap(),
            INTERLEAVED_THINKING_BETA
        );

        let req_none = apply_per_message_effort_header(
            client.post("https://example.com/messages"),
            "claude-sonnet-4-5",
            "low",
            false,
        )
        .build()
        .unwrap();
        assert!(req_none.headers().get("anthropic-beta").is_none());
    }
}
