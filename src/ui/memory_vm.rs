//! Memory view-model supporting search, view, edit (invalidating verification),
//! confirmed delete, and JSON export. Password-field entries are never shown or exported.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use super::MemoryRow;

/// In-memory editable representation of a saved UI Memory entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditableMemoryEntry {
    pub id: String,
    pub phrase: String,
    pub action_summary: String,
    pub verified: bool,
    pub uses: u32,
    #[serde(default)]
    pub is_password_field: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MemoryViewModel {
    entries: Vec<EditableMemoryEntry>,
    pub search_query: String,
    pub pending_delete_id: Option<String>,
}

impl MemoryViewModel {
    pub fn new(entries: Vec<EditableMemoryEntry>) -> Self {
        // Never allow password-field entries into the Memory UI.
        let filtered = entries
            .into_iter()
            .filter(|e| !e.is_password_field && !contains_password_marker(&e.phrase))
            .collect();
        Self {
            entries: filtered,
            search_query: String::new(),
            pending_delete_id: None,
        }
    }

    pub fn visible_rows(&self) -> Vec<MemoryRow> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.entries
            .iter()
            .filter(|e| {
                !e.is_password_field
                    && (q.is_empty()
                        || e.phrase.to_ascii_lowercase().contains(&q)
                        || e.action_summary.to_ascii_lowercase().contains(&q))
            })
            .map(|e| MemoryRow {
                id: e.id.as_str().into(),
                phrase: e.phrase.as_str().into(),
                action_summary: e.action_summary.as_str().into(),
                verified: e.verified,
                uses: e.uses as i32,
                read_only: e.id.starts_with("md:"),
            })
            .collect()
    }

    /// Edit an entry. Editing ALWAYS clears `verified = false` so it must pass
    /// verification again before Aries will reuse it automatically.
    pub fn edit_entry(
        &mut self,
        id: &str,
        new_phrase: &str,
        new_summary: &str,
    ) -> Result<(), &'static str> {
        let p = new_phrase.trim();
        let s = new_summary.trim();
        if p.is_empty() || s.is_empty() {
            return Err("Phrase and action summary cannot be empty.");
        }
        if contains_password_marker(p) || contains_password_marker(s) {
            return Err("Password-field data cannot be saved in Memory.");
        }
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) else {
            return Err("Memory entry not found.");
        };
        entry.phrase = p.into();
        entry.action_summary = s.into();
        entry.verified = false;
        Ok(())
    }

    /// Step 1 of delete: require explicit confirmation before deleting.
    pub fn request_delete(&mut self, id: &str) {
        if self.entries.iter().any(|e| e.id == id) {
            self.pending_delete_id = Some(id.into());
        }
    }

    pub fn cancel_delete(&mut self) {
        self.pending_delete_id = None;
    }

    /// Step 2 of delete: remove only when confirmed for the matching ID.
    pub fn confirm_delete(&mut self, id: &str) -> bool {
        if self.pending_delete_id.as_deref() != Some(id) {
            return false;
        }
        self.pending_delete_id = None;
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() < before
    }

    /// Default persistent JSON store path for the Memory tab UI.
    pub fn default_store_path() -> std::path::PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        base.join("Aries").join("ui_memory.json")
    }

    /// Load entries from disk, filtering out any password-field items.
    pub fn load_from_file(path: &Path) -> Self {
        let entries: Vec<EditableMemoryEntry> = fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self::new(entries)
    }

    /// Merge read-only non-password lines from DeskDive's `memory/*.md` files when displaying.
    pub fn load_markdown_notes(&mut self, memory_dir: &Path) {
        let Ok(read_dir) = fs::read_dir(memory_dir) else {
            return;
        };
        for item in read_dir.flatten() {
            let p = item.path();
            if p.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let file_name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("memory.md")
                .to_string();
            let Ok(text) = fs::read_to_string(&p) else {
                continue;
            };
            for (idx, line) in text.lines().enumerate() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') || contains_password_marker(t) {
                    continue;
                }
                let id = format!("md:{file_name}:{idx}");
                if !self.entries.iter().any(|e| e.id == id) {
                    self.entries.push(EditableMemoryEntry {
                        id,
                        phrase: t.to_string(),
                        action_summary: format!("Saved note from memory/{file_name}"),
                        verified: true,
                        uses: 0,
                        is_password_field: false,
                    });
                }
            }
        }
    }

    /// Look up an editable entry's current `(phrase, summary)`.
    pub fn get_entry(&self, id: &str) -> Option<(&str, &str)> {
        self.entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| (e.phrase.as_str(), e.action_summary.as_str()))
    }

    /// Save current non-password entries atomically back to disk.
    pub fn save_to_file(&self, path: &Path) -> std::io::Result<usize> {
        self.export_json(path)
    }

    /// Export non-password entries as pretty JSON (atomic write).
    pub fn export_json(&self, path: &Path) -> std::io::Result<usize> {
        let safe: Vec<&EditableMemoryEntry> = self
            .entries
            .iter()
            .filter(|e| !e.is_password_field)
            .collect();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&safe)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(safe.len())
    }
}

fn contains_password_marker(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("password:") || lower.contains("api_key=") || lower.contains("bearer ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> MemoryViewModel {
        MemoryViewModel::new(vec![
            EditableMemoryEntry {
                id: "1".into(),
                phrase: "scroll down".into(),
                action_summary: "Wheel down".into(),
                verified: true,
                uses: 5,
                is_password_field: false,
            },
            EditableMemoryEntry {
                id: "2".into(),
                phrase: "password: secret".into(),
                action_summary: "Should never appear".into(),
                verified: false,
                uses: 0,
                is_password_field: true,
            },
        ])
    }

    #[test]
    fn hides_password_entries_and_invalidates_verified_on_edit() {
        let mut vm = sample();
        assert_eq!(vm.visible_rows().len(), 1);
        vm.edit_entry("1", "scroll down slowly", "Wheel down 2 notches")
            .unwrap();
        assert!(!vm.visible_rows()[0].verified);
    }

    #[test]
    fn delete_requires_confirmation_and_export_excludes_passwords() {
        let mut vm = sample();
        assert!(!vm.confirm_delete("1"));
        vm.request_delete("1");
        assert!(vm.confirm_delete("1"));
        assert!(vm.visible_rows().is_empty());

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("memory_export.json");
        let count = sample().export_json(&out).unwrap();
        assert_eq!(count, 1);
        let text = fs::read_to_string(&out).unwrap();
        assert!(!text.contains("secret"));
    }
}
