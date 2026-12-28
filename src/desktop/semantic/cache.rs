//! Per-window UI Automation element cache.
//!
//! Avoids re-walking unchanged windows across consecutive actions. Entries are
//! keyed by native window handle (`hwnd`) and invalidated whenever the window
//! version changes, focus changes, a UIA structure-changed event fires, or a
//! mutating action runs on that window.

use std::collections::HashMap;

use crate::desktop::Rect;

/// Lightweight cached representation of one UI Automation element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiElement {
    pub id: u32,
    pub role: String,
    pub name: Option<String>,
    pub bounds: Option<Rect>,
    pub protected: bool,
}

#[derive(Clone, Debug)]
struct CacheEntry {
    version: u64,
    elements: Vec<UiElement>,
}

/// Per-window UIA element cache keyed by native window handle (`isize`).
#[derive(Clone, Debug, Default)]
pub struct ElementCache {
    entries: HashMap<isize, CacheEntry>,
}

impl ElementCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return cached elements for `(hwnd, version)`, calling `fetch` only when
    /// the window is missing or its version changed.
    pub fn get_or_refresh(
        &mut self,
        hwnd: isize,
        version: u64,
        fetch: impl FnOnce() -> Vec<UiElement>,
    ) -> &[UiElement] {
        let needs_refresh = self
            .entries
            .get(&hwnd)
            .is_none_or(|entry| entry.version != version);
        if needs_refresh {
            let elements = fetch();
            self.entries.insert(hwnd, CacheEntry { version, elements });
        }
        &self
            .entries
            .get(&hwnd)
            .expect("entry inserted above")
            .elements
    }

    /// Invalidate the cached elements for a single window (e.g. after a
    /// mutating action, focus change, or UIA structure-changed event).
    pub fn invalidate(&mut self, hwnd: isize) {
        self.entries.remove(&hwnd);
    }

    /// Clear all cached window entries.
    pub fn invalidate_all(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elem(id: u32, name: &str) -> UiElement {
        UiElement {
            id,
            role: "button".into(),
            name: Some(name.into()),
            bounds: Some(Rect {
                x: id as i32 * 10,
                y: 0,
                width: 40,
                height: 24,
            }),
            protected: false,
        }
    }

    #[test]
    fn get_or_refresh_reuses_same_window_version_and_refreshes_on_change() {
        let mut cache = ElementCache::new();
        let mut fetches = 0usize;

        let first = cache.get_or_refresh(101, 1, || {
            fetches += 1;
            vec![elem(1, "OK")]
        });
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].name.as_deref(), Some("OK"));
        assert_eq!(fetches, 1);

        // Same (hwnd, version): no fetch.
        let second = cache.get_or_refresh(101, 1, || {
            fetches += 1;
            vec![elem(2, "ShouldNotFetch")]
        });
        assert_eq!(second[0].name.as_deref(), Some("OK"));
        assert_eq!(fetches, 1);

        // Different hwnd: fetches only for 202.
        let other = cache.get_or_refresh(202, 1, || {
            fetches += 1;
            vec![elem(3, "Cancel")]
        });
        assert_eq!(other[0].name.as_deref(), Some("Cancel"));
        assert_eq!(fetches, 2);

        // Version bump on 101: fetches for 101 only.
        let updated = cache.get_or_refresh(101, 2, || {
            fetches += 1;
            vec![elem(4, "Save")]
        });
        assert_eq!(updated[0].name.as_deref(), Some("Save"));
        assert_eq!(fetches, 3);

        // 202 stays cached at version 1.
        let other_cached = cache.get_or_refresh(202, 1, || {
            fetches += 1;
            vec![]
        });
        assert_eq!(other_cached[0].name.as_deref(), Some("Cancel"));
        assert_eq!(fetches, 3);
    }

    #[test]
    fn invalidate_clears_only_target_window() {
        let mut cache = ElementCache::new();
        cache.get_or_refresh(10, 1, || vec![elem(1, "A")]);
        cache.get_or_refresh(20, 1, || vec![elem(2, "B")]);
        assert_eq!(cache.len(), 2);

        cache.invalidate(10);
        assert_eq!(cache.len(), 1);

        let mut fetches = 0usize;
        let _ = cache.get_or_refresh(20, 1, || {
            fetches += 1;
            vec![]
        });
        assert_eq!(fetches, 0);

        let _ = cache.get_or_refresh(10, 1, || {
            fetches += 1;
            vec![elem(3, "A2")]
        });
        assert_eq!(fetches, 1);
    }
}
