//! Per-app instruction notes stored locally in `%LOCALAPPDATA%\Aries\app_notes.json`.
//! An app's notes are scoped to that app only and never disable safety confirmations.
//!
//! Adapted from Freefall's `AppNotesModel.swift` (MIT License, Copyright (c) 2026 Freefall contributors).

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub const MAX_NOTE_LEN: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppNotesStore {
    #[serde(default)]
    pub apps: BTreeMap<String, Vec<String>>,
}

impl AppNotesStore {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Could not create data dir: {e}"))?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|e| format!("Serialize error: {e}"))?;
        fs::write(path, json).map_err(|e| format!("Could not save app notes: {e}"))
    }

    pub fn add_note(&mut self, app: &str, note: &str) -> Result<(), String> {
        let app_key = app.trim();
        let text = note.trim();
        if app_key.is_empty() {
            return Err("Pick or type an app name first.".into());
        }
        if text.is_empty() {
            return Err("Note cannot be empty.".into());
        }
        if text.chars().count() > MAX_NOTE_LEN {
            return Err(format!("Keep notes under {MAX_NOTE_LEN} characters."));
        }
        self.apps
            .entry(app_key.to_string())
            .or_default()
            .push(text.to_string());
        Ok(())
    }

    pub fn remove_app(&mut self, app: &str) {
        self.apps.remove(app.trim());
    }

    pub fn notes_for(&self, app: &str) -> &[String] {
        self.apps.get(app.trim()).map(Vec::as_slice).unwrap_or(&[])
    }
}

pub fn default_app_notes_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Aries").join("app_notes.json")
}

/// Enumerate visible top-level window titles for the Private mode & per-app notes pickers.
#[cfg(windows)]
pub fn list_open_apps() -> Vec<String> {
    use std::collections::BTreeSet;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, IsWindowVisible},
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut buf = [0u16; 128];
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if len > 0 {
                let title = String::from_utf16_lossy(&buf[..len as usize]);
                let trimmed = title.trim();
                if !trimmed.is_empty() && trimmed != "Program Manager" && trimmed != "Aries" {
                    let set = &mut *(lparam as *mut BTreeSet<String>);
                    set.insert(trimmed.to_string());
                }
            }
            1
        }
    }

    let mut set = BTreeSet::<String>::new();
    unsafe {
        EnumWindows(
            Some(enum_proc),
            (&mut set as *mut BTreeSet<String>) as LPARAM,
        );
    }
    set.into_iter().take(30).collect()
}

#[cfg(not(windows))]
pub fn list_open_apps() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_remove_and_validate_notes() {
        let mut store = AppNotesStore::default();
        assert!(store.add_note("", "Sign emails with - Alex").is_err());
        assert!(store.add_note("Outlook", "   ").is_err());
        assert!(
            store
                .add_note("Outlook", &"x".repeat(MAX_NOTE_LEN + 1))
                .is_err()
        );
        store
            .add_note("Outlook", "Sign emails with - Alex")
            .unwrap();
        assert_eq!(store.notes_for("Outlook"), &["Sign emails with - Alex"]);
        store.remove_app("Outlook");
        assert!(store.notes_for("Outlook").is_empty());
    }
}
