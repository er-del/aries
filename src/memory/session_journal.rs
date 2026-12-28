//! Per-session working memory merging voice and typed turns.
//!
//! Keeps the active goal, plan, last 10 actions (command + outcome), open app,
//! recent names, and recent files so follow-ups like "it", "that one", and
//! "again" resolve naturally. Credentials and passwords are redacted via
//! `telemetry::action_log::redact_secrets` and never stored verbatim.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::telemetry::action_log::{now_unix_ms, redact_secrets};

pub const MAX_JOURNAL_ACTIONS: usize = 10;
pub const MAX_JOURNAL_RECENT_ITEMS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnSource {
    Voice,
    Text,
}

impl TurnSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Voice => "voice",
            Self::Text => "text",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalAction {
    pub source: TurnSource,
    pub command: String,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_app: Option<String>,
    pub timestamp_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionJournal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default)]
    pub plan: Vec<String>,
    #[serde(default)]
    pub last_10_actions: VecDeque<JournalAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_app: Option<String>,
    #[serde(default)]
    pub recent_names: VecDeque<String>,
    #[serde(default)]
    pub recent_files: VecDeque<String>,
}

fn scrub(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("password:") || lower.starts_with("password=") {
        return "[redacted password input]".into();
    }
    let cleaned = redact_secrets(trimmed);
    cleaned.chars().take(160).collect()
}

fn push_recent(list: &mut VecDeque<String>, raw: &str) {
    let cleaned = scrub(raw);
    if cleaned.is_empty() || cleaned == "[redacted password input]" {
        return;
    }
    list.retain(|existing| !existing.eq_ignore_ascii_case(&cleaned));
    if list.len() >= MAX_JOURNAL_RECENT_ITEMS {
        list.pop_front();
    }
    list.push_back(cleaned);
}

impl SessionJournal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_goal(&mut self, goal: &str) {
        let cleaned = scrub(goal);
        self.goal = (!cleaned.is_empty()).then_some(cleaned);
    }

    pub fn set_plan(&mut self, steps: impl IntoIterator<Item = impl AsRef<str>>) {
        self.plan = steps
            .into_iter()
            .map(|s| scrub(s.as_ref()))
            .filter(|s| !s.is_empty())
            .take(8)
            .collect();
    }

    pub fn note_open_app(&mut self, app: &str) {
        let cleaned = scrub(app);
        if !cleaned.is_empty() {
            self.open_app = Some(cleaned);
        }
    }

    pub fn record_name(&mut self, name: &str) {
        push_recent(&mut self.recent_names, name);
    }

    pub fn record_file(&mut self, path: &str) {
        push_recent(&mut self.recent_files, path);
    }

    pub fn record_action(
        &mut self,
        source: TurnSource,
        command: &str,
        outcome: &str,
        target_app: Option<&str>,
        is_password: bool,
    ) {
        let safe_command = if is_password {
            "[redacted password input]".to_owned()
        } else {
            scrub(command)
        };
        let safe_outcome = scrub(outcome);
        let safe_app = target_app
            .map(scrub)
            .filter(|s| !s.is_empty());
        if let Some(app) = &safe_app {
            self.open_app = Some(app.clone());
        }
        if self.last_10_actions.len() >= MAX_JOURNAL_ACTIONS {
            self.last_10_actions.pop_front();
        }
        self.last_10_actions.push_back(JournalAction {
            source,
            command: safe_command,
            outcome: safe_outcome,
            target_app: safe_app,
            timestamp_ms: now_unix_ms(),
        });
    }

    pub fn last_action(&self) -> Option<&JournalAction> {
        self.last_10_actions.back()
    }

    pub fn actions(&self) -> &VecDeque<JournalAction> {
        &self.last_10_actions
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Format compact working memory for follow-ups ("it", "that one", "again").
    pub fn to_prompt_summary(&self) -> String {
        let mut lines = Vec::new();
        if let Some(goal) = &self.goal {
            lines.push(format!("Goal: {goal}"));
        }
        if !self.plan.is_empty() {
            lines.push(format!("Plan: {}", self.plan.join(" -> ")));
        }
        if let Some(app) = &self.open_app {
            lines.push(format!("Open app: {app}"));
        }
        if !self.recent_files.is_empty() {
            let files: Vec<&str> = self.recent_files.iter().map(String::as_str).collect();
            lines.push(format!("Recent files: {}", files.join(", ")));
        }
        if !self.recent_names.is_empty() {
            let names: Vec<&str> = self.recent_names.iter().map(String::as_str).collect();
            lines.push(format!("Recent names: {}", names.join(", ")));
        }
        if !self.last_10_actions.is_empty() {
            let entries: Vec<String> = self
                .last_10_actions
                .iter()
                .map(|a| format!("[{}] {} -> {}", a.source.as_str(), a.command, a.outcome))
                .collect();
            lines.push(format!("Last actions: {}", entries.join("; ")));
        }
        lines.join("\n")
    }

    /// Compact single-line screen summary injected on every model turn.
    pub fn format_screen_summary(
        app: Option<&str>,
        title: Option<&str>,
        url: Option<&str>,
    ) -> String {
        let mut parts = Vec::new();
        if let Some(a) = app.map(scrub).filter(|s| !s.is_empty()) {
            parts.push(format!("app={a}"));
        }
        if let Some(t) = title.map(scrub).filter(|s| !s.is_empty()) {
            parts.push(format!("title={t}"));
        }
        if let Some(u) = url.map(scrub).filter(|s| !s.is_empty()) {
            parts.push(format!("url={u}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("Screen: {}", parts.join(" | "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_caps_at_ten_merges_voice_and_text_and_redacts_secrets() {
        let mut journal = SessionJournal::new();
        for i in 0..12 {
            let src = if i % 2 == 0 {
                TurnSource::Voice
            } else {
                TurnSource::Text
            };
            journal.record_action(src, &format!("cmd {i}"), "ok", Some("Notepad"), false);
        }
        assert_eq!(journal.actions().len(), MAX_JOURNAL_ACTIONS);
        assert_eq!(journal.actions().front().unwrap().command, "cmd 2");
        assert_eq!(journal.actions().front().unwrap().source, TurnSource::Voice);
        assert_eq!(journal.actions().back().unwrap().command, "cmd 11");
        assert_eq!(journal.actions().back().unwrap().source, TurnSource::Text);

        // Password entries and inline secrets must never be stored verbatim.
        journal.record_action(TurnSource::Text, "my-secret-pw", "typed", Some("Chrome"), true);
        let last = journal.last_action().unwrap();
        assert_eq!(last.command, "[redacted password input]");
        assert!(!last.command.contains("my-secret-pw"));

        journal.record_action(
            TurnSource::Voice,
            "set api_key=sk-1234567890abcdef",
            "ok",
            Some("Terminal"),
            false,
        );
        assert!(!journal.last_action().unwrap().command.contains("sk-1234567890abcdef"));

        journal.clear();
        assert!(journal.actions().is_empty());
        assert!(journal.goal.is_none());
        assert!(journal.open_app.is_none());
    }

    #[test]
    fn prompt_summary_formats_pronoun_context() {
        let mut journal = SessionJournal::new();
        journal.set_goal("Send draft report");
        journal.set_plan(["Open Explorer", "Attach report.pdf", "Send to Maya"]);
        journal.note_open_app("Explorer");
        journal.record_file("report.pdf");
        journal.record_name("Maya");
        journal.record_action(TurnSource::Voice, "open report.pdf", "verified", Some("Chrome"), false);

        let summary = journal.to_prompt_summary();
        assert!(summary.contains("Goal: Send draft report"));
        assert!(summary.contains("Open app: Chrome"));
        assert!(summary.contains("Recent files: report.pdf"));
        assert!(summary.contains("Recent names: Maya"));
        assert!(summary.contains("[voice] open report.pdf -> verified"));

        let screen = SessionJournal::format_screen_summary(
            Some("Chrome"),
            Some("Inbox - Gmail"),
            Some("https://mail.google.com"),
        );
        assert_eq!(screen, "Screen: app=Chrome | title=Inbox - Gmail | url=https://mail.google.com");
    }
}
