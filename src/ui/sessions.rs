//! Isolated conversation/task sessions for Aries.
//!
//! Each session owns its own transcript/context history so switching to a
//! different or newly created session never leaks context from another session.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Maximum number of turns kept per session for context injection.
pub const MAX_TURNS_PER_SESSION: usize = 24;

/// Maximum number of sessions retained in `sessions.json`.
pub const MAX_SESSIONS: usize = 40;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTurn {
    /// `"user"` or `"assistant"`.
    pub role: String,
    pub text: String,
    pub timestamp_ms: u64,
}

/// Maximum retained serialized size of `sessions.json` (4 MB cap from Benson's `ConversationMemory.cs`).
pub const MAX_SESSIONS_FILE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionEntry {
    pub id: String,
    pub title: String,
    pub created_ms: u64,
    pub last_active_ms: u64,
    #[serde(default)]
    pub saw_outside_text: bool,
    #[serde(default)]
    pub turns: Vec<SessionTurn>,
}

impl SessionEntry {
    fn new(title: String) -> Self {
        let now = now_ms();
        Self {
            id: Uuid::new_v4().to_string(),
            title,
            created_ms: now,
            last_active_ms: now,
            saw_outside_text: false,
            turns: Vec::new(),
        }
    }
}

fn sanitize_turn_text(raw: &str) -> String {
    let redacted = crate::privacy_shield::redact_secrets(raw.trim());
    redacted
        .replace(['\r', '\n', '\u{0085}', '\u{2028}', '\u{2029}'], " ")
        .chars()
        .take(1200)
        .collect()
}

/// Persistent collection of isolated sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStore {
    pub active_id: String,
    pub sessions: Vec<SessionEntry>,
    #[serde(default = "default_next_index")]
    next_index: u32,
}

fn default_next_index() -> u32 {
    2
}

impl Default for SessionStore {
    fn default() -> Self {
        let first = SessionEntry::new("Session 1".into());
        let id = first.id.clone();
        Self {
            active_id: id,
            sessions: vec![first],
            next_index: 2,
        }
    }
}

impl SessionStore {
    pub fn default_path(data_dir: &Path) -> PathBuf {
        data_dir.join("sessions.json")
    }

    pub fn load_or_default(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut store = match serde_json::from_str::<Self>(&raw) {
            Ok(s) => s,
            Err(err) => {
                let backup = path.with_extension(format!("json.corrupt-{}", now_ms()));
                if let Err(io_err) = fs::rename(path, &backup) {
                    tracing::warn!(
                        error = %err,
                        backup_error = %io_err,
                        path = %path.display(),
                        "corrupt sessions.json; failed to back up"
                    );
                } else {
                    tracing::warn!(
                        error = %err,
                        backup = %backup.display(),
                        "corrupt sessions.json backed up before resetting"
                    );
                }
                return Self::default();
            }
        };
        if store.sessions.is_empty() {
            return Self::default();
        }
        if !store.sessions.iter().any(|s| s.id == store.active_id) {
            store.active_id = store.sessions[0].id.clone();
        }
        if store.next_index == 0 {
            store.next_index = store.sessions.len() as u32 + 1;
        }
        store
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        if json.len() > MAX_SESSIONS_FILE_BYTES {
            let mut trimmed = self.clone();
            while trimmed.sessions.len() > 1 {
                trimmed.sessions.pop();
                if let Ok(candidate) = serde_json::to_string_pretty(&trimmed)
                    && candidate.len() <= MAX_SESSIONS_FILE_BYTES
                {
                    json = candidate;
                    break;
                }
            }
        }
        let tmp = path.with_extension(format!("json.{}.tmp", Uuid::new_v4()));
        {
            use std::io::Write;
            let mut file = fs::File::create(&tmp)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }

    /// Remove persisted `sessions.json` (used when `remembers_conversation` is turned off).
    pub fn purge_persisted_file(path: &Path) -> std::io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn active(&self) -> &SessionEntry {
        self.sessions
            .iter()
            .find(|s| s.id == self.active_id)
            .unwrap_or(&self.sessions[0])
    }

    pub fn active_id(&self) -> &str {
        &self.active().id
    }

    pub fn active_title(&self) -> &str {
        &self.active().title
    }

    pub fn list(&self) -> &[SessionEntry] {
        &self.sessions
    }

    /// Create a fresh isolated session (empty context) and make it active.
    pub fn new_session(&mut self, title: Option<&str>) -> &SessionEntry {
        let label = match title.map(str::trim).filter(|s| !s.is_empty()) {
            Some(t) => t.chars().take(40).collect(),
            None => {
                let n = self.next_index;
                self.next_index = self.next_index.saturating_add(1);
                format!("Session {n}")
            }
        };
        let entry = SessionEntry::new(label);
        let id = entry.id.clone();
        self.sessions.insert(0, entry);
        if self.sessions.len() > MAX_SESSIONS {
            self.sessions.truncate(MAX_SESSIONS);
        }
        self.active_id = id;
        self.active()
    }

    /// Switch to an existing session by ID. Returns false if not found.
    pub fn switch_to(&mut self, id: &str) -> bool {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            s.last_active_ms = now_ms();
            self.active_id = s.id.clone();
            true
        } else {
            false
        }
    }

    /// Append a turn strictly to the currently active session.
    pub fn record_turn(&mut self, role: &str, text: &str) {
        let target_id = self.active_id.clone();
        self.record_turn_for_session(&target_id, role, text);
    }

    /// Append a turn to a specific session ID so late background replies never leak
    /// into a different session after the user switches sessions.
    pub fn record_turn_for_session(&mut self, session_id: &str, role: &str, text: &str) {
        let clean = sanitize_turn_text(text);
        if clean.trim().is_empty() {
            return;
        }
        let Some(session) = self.sessions.iter_mut().find(|s| s.id == session_id) else {
            return;
        };
        // Avoid duplicating identical consecutive assistant streaming updates.
        if role == "assistant"
            && let Some(last) = session.turns.last_mut()
            && last.role == "assistant"
            && (clean.starts_with(&last.text) || last.text == clean)
        {
            last.text = clean;
            last.timestamp_ms = now_ms();
            session.last_active_ms = last.timestamp_ms;
            return;
        }
        let now = now_ms();
        session.turns.push(SessionTurn {
            role: role.to_string(),
            text: clean.clone(),
            timestamp_ms: now,
        });
        if session.turns.len() > MAX_TURNS_PER_SESSION {
            let drain = session.turns.len() - MAX_TURNS_PER_SESSION;
            session.turns.drain(0..drain);
        }
        session.last_active_ms = now;
        // Auto-title default sessions after the first user message.
        if role == "user" && session.title.starts_with("Session ") && session.turns.len() == 1 {
            let snippet: String = clean.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = snippet.chars().take(28).collect();
            if !short.is_empty() {
                session.title = if snippet.chars().count() > 28 {
                    format!("{short}…")
                } else {
                    short
                };
            }
        }
    }

    /// Rename a session by ID. Returns `false` if ID is missing or title is blank.
    pub fn rename_session(&mut self, id: &str, new_title: &str) -> bool {
        let trimmed: String = new_title
            .replace(['\r', '\n', '\u{0085}', '\u{2028}', '\u{2029}'], " ")
            .trim()
            .chars()
            .take(40)
            .collect();
        if trimmed.is_empty() {
            return false;
        }
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
            session.title = trimmed;
            session.last_active_ms = now_ms();
            true
        } else {
            false
        }
    }

    /// Return the latest assistant reply text in the active session (if any).
    pub fn last_assistant_reply(&self) -> Option<&str> {
        self.active()
            .turns
            .iter()
            .rev()
            .find(|t| t.role == "assistant")
            .map(|t| t.text.as_str())
    }

    /// Mark whether the active session has seen untrusted external/screen text.
    pub fn mark_saw_outside_text(&mut self) {
        let target_id = self.active_id.clone();
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == target_id) {
            session.saw_outside_text = true;
        }
    }

    /// Clear turns (and auto-title taint) for the active session only.
    pub fn clear_active(&mut self) {
        let target_id = self.active_id.clone();
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == target_id) {
            session.turns.clear();
            session.saw_outside_text = false;
            session.last_active_ms = now_ms();
        }
    }

    /// Delete a session by ID. If deleting the last remaining session, automatically
    /// creates and activates a fresh empty session so Aries always has an active session.
    pub fn delete_session(&mut self, id: &str) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|s| s.id != id);
        if self.sessions.len() == before {
            return false;
        }
        if self.sessions.is_empty() {
            let n = self.next_index;
            self.next_index = self.next_index.saturating_add(1);
            let fresh = SessionEntry::new(format!("Session {n}"));
            self.active_id = fresh.id.clone();
            self.sessions.push(fresh);
        } else if self.active_id == id {
            self.active_id = self.sessions[0].id.clone();
        }
        true
    }

    /// Render a compact context block strictly from the ACTIVE session's turns.
    /// Empty string for a fresh session so zero prior context leaks.
    pub fn context_prefix_for_active(&self) -> String {
        let session = self.active();
        if session.turns.is_empty() {
            return String::new();
        }
        let mut out = String::from("Current session history (use only this session's context):\n");
        let start = session.turns.len().saturating_sub(10);
        for turn in &session.turns[start..] {
            let speaker = if turn.role == "user" { "User" } else { "Aries" };
            let line: String = turn.text.replace('\n', " ").chars().take(320).collect();
            out.push_str(&format!("- {speaker}: {line}\n"));
        }
        out
    }

    /// Return `(id, title, is_active)` tuples suitable for UI pickers and tray menus.
    pub fn summaries(&self) -> Vec<(String, String, bool)> {
        self.sessions
            .iter()
            .map(|s| (s.id.clone(), s.title.clone(), s.id == self.active_id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_isolate_context_completely() {
        let mut store = SessionStore::default();
        let s1 = store.active_id().to_string();
        store.record_turn("user", "Remember secret alpha");
        store.record_turn("assistant", "Got it, alpha.");
        assert!(store.context_prefix_for_active().contains("alpha"));

        let s2 = store.new_session(None).id.clone();
        assert_ne!(s1, s2);
        assert!(store.context_prefix_for_active().is_empty());
        store.record_turn("user", "Open calculator");
        assert!(!store.context_prefix_for_active().contains("alpha"));
        assert!(store.context_prefix_for_active().contains("calculator"));

        assert!(store.switch_to(&s1));
        assert!(store.context_prefix_for_active().contains("alpha"));
        assert!(!store.context_prefix_for_active().contains("calculator"));
    }

    #[test]
    fn session_store_round_trips_and_caps_turns() {
        let dir = tempfile::tempdir().unwrap();
        let path = SessionStore::default_path(dir.path());
        let mut store = SessionStore::default();
        for i in 0..30 {
            store.record_turn("user", &format!("msg {i}"));
        }
        assert_eq!(store.active().turns.len(), MAX_TURNS_PER_SESSION);
        store.save_to(&path).unwrap();

        let loaded = SessionStore::load_or_default(&path);
        assert_eq!(loaded.active_id(), store.active_id());
        assert_eq!(loaded.active().turns.len(), MAX_TURNS_PER_SESSION);
        let mut loaded = loaded;
        let active = loaded.active_id().to_string();
        assert!(loaded.delete_session(&active));
        assert_ne!(loaded.active_id(), active);
        assert_eq!(loaded.list().len(), 1);
        assert!(loaded.active().turns.is_empty());
    }

    #[test]
    fn rename_and_targeted_record_prevent_cross_session_leak() {
        let mut store = SessionStore::default();
        let s1 = store.active_id().to_string();
        assert!(store.rename_session(&s1, "Research\nNotes"));
        assert_eq!(store.active_title(), "Research Notes");
        assert!(!store.rename_session(&s1, "   "));

        let s2 = store.new_session(Some("Work")).id.clone();
        store.record_turn_for_session(&s1, "assistant", "late reply for s1");
        assert!(store.active().turns.is_empty());
        assert!(store.switch_to(&s1));
        assert_eq!(store.last_assistant_reply(), Some("late reply for s1"));
        assert_ne!(s1, s2);
    }

    #[test]
    fn redacts_secrets_strips_newlines_and_backs_up_corrupt_json() {
        let mut store = SessionStore::default();
        store.record_turn(
            "user",
            "key=sk-1234567890abcdefghijklmnop\nline2\u{2028}line3",
        );
        let text = &store.active().turns[0].text;
        assert!(!text.contains("sk-1234567890abcdefghijklmnop"));
        assert!(!text.contains('\n'));
        assert!(!text.contains('\u{2028}'));

        let dir = tempfile::tempdir().unwrap();
        let path = SessionStore::default_path(dir.path());
        fs::write(&path, "{ not valid json").unwrap();
        let recovered = SessionStore::load_or_default(&path);
        assert_eq!(recovered.list().len(), 1);
        let backups: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1);
        SessionStore::purge_persisted_file(&path).unwrap();
    }

    #[test]
    fn assistant_streaming_updates_last_turn_in_place() {
        let mut store = SessionStore::default();
        store.record_turn("user", "Say hi");
        store.record_turn("assistant", "Hello");
        store.record_turn("assistant", "Hello there!");
        assert_eq!(store.active().turns.len(), 2);
        assert_eq!(store.active().turns[1].text, "Hello there!");
    }
}
