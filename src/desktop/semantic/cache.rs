//! Per-window and revision-bound UI Automation element cache.
//!
//! Avoids re-walking unchanged windows across consecutive actions. Revision-bound
//! entries are keyed by surface binding, observation ID, window identity,
//! topology revision, and layout revision, and invalidated whenever focus,
//! window identity, or revisions change. Mismatched reads fail closed with
//! `RefusalCode::StaleContext` or `RefusalCode::StaleTarget`.

use std::collections::HashMap;

use crate::{
    control::RefusalCode,
    desktop::{Observation, Rect, SemanticSnapshot, WindowIdentity},
    surface::SurfaceBindingRef,
};

/// Lightweight cached representation of one UI Automation element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiElement {
    pub id: u32,
    pub role: String,
    pub name: Option<String>,
    pub bounds: Option<Rect>,
    pub protected: bool,
}

impl UiElement {
    /// Convert a semantic snapshot node while preserving protected redaction.
    pub fn from_snapshot_node(node: &crate::desktop::semantic::SemanticNode) -> Self {
        Self {
            id: node.id,
            role: node.role.clone(),
            name: if node.protected {
                None
            } else {
                node.name.clone()
            },
            bounds: if node.protected { None } else { node.bounds },
            protected: node.protected,
        }
    }
}

/// Convert all nodes in a [`SemanticSnapshot`] to cached [`UiElement`] values.
/// Protected controls never retain names or bounds.
pub fn elements_from_snapshot(snapshot: &SemanticSnapshot) -> Vec<UiElement> {
    snapshot
        .nodes
        .iter()
        .map(UiElement::from_snapshot_node)
        .collect()
}

/// Revision- and identity-bound key for cached semantic elements.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SemanticCacheKey {
    pub observation_id: u64,
    pub surface: SurfaceBindingRef,
    pub window_id: String,
    pub process_id: Option<u32>,
    pub topology_revision: u64,
    pub layout_revision: u64,
}

impl SemanticCacheKey {
    /// Build a cache key from an observation and its active surface revisions.
    /// Returns `None` when the observation has no active window or an empty ID.
    pub fn from_observation(
        observation: &Observation,
        surface: SurfaceBindingRef,
        topology_revision: u64,
        layout_revision: u64,
    ) -> Option<Self> {
        let active = observation.active_window.as_ref()?;
        let window_id = active.id.trim();
        if window_id.is_empty() {
            return None;
        }
        Some(Self {
            observation_id: observation.observation_id,
            surface,
            window_id: window_id.to_owned(),
            process_id: None,
            topology_revision,
            layout_revision,
        })
    }

    /// Build a cache key from explicit observation, surface, and window identity.
    pub fn from_parts(
        observation_id: u64,
        surface: SurfaceBindingRef,
        window: &WindowIdentity,
        topology_revision: u64,
        layout_revision: u64,
    ) -> Self {
        Self {
            observation_id,
            surface,
            window_id: window.id.clone(),
            process_id: window.process_id,
            topology_revision,
            layout_revision,
        }
    }

    /// Verify that a cached key still matches the live context and target.
    pub fn matches(&self, live: &Self) -> Result<(), RefusalCode> {
        if self.surface != live.surface
            || self.topology_revision != live.topology_revision
            || self.layout_revision != live.layout_revision
        {
            return Err(RefusalCode::StaleContext);
        }
        if self.window_id != live.window_id
            || self.process_id != live.process_id
            || self.observation_id != live.observation_id
        {
            return Err(RefusalCode::StaleTarget);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct CacheEntry {
    version: u64,
    elements: Vec<UiElement>,
}

#[derive(Clone, Debug)]
struct BoundCacheEntry {
    key: SemanticCacheKey,
    elements: Vec<UiElement>,
}

/// Per-window and revision-bound UIA element cache.
#[derive(Clone, Debug, Default)]
pub struct ElementCache {
    entries: HashMap<isize, CacheEntry>,
    bound: HashMap<SurfaceBindingRef, BoundCacheEntry>,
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
        use std::collections::hash_map::Entry;
        match self.entries.entry(hwnd) {
            Entry::Vacant(slot) => {
                let elements = fetch();
                &slot.insert(CacheEntry { version, elements }).elements
            }
            Entry::Occupied(mut slot) => {
                if slot.get().version != version {
                    let entry = slot.get_mut();
                    entry.version = version;
                    entry.elements = fetch();
                }
                &slot.into_mut().elements
            }
        }
    }

    /// Store elements bound to `key`, replacing any previous entry for that surface.
    pub fn store_bound(&mut self, key: SemanticCacheKey, elements: Vec<UiElement>) -> &[UiElement] {
        let surface = key.surface;
        self.bound
            .insert(surface, BoundCacheEntry { key, elements });
        self.bound
            .get(&surface)
            .map(|entry| entry.elements.as_slice())
            .unwrap_or(&[])
    }

    /// Store converted nodes from a [`SemanticSnapshot`] bound to `key`.
    pub fn store_snapshot(
        &mut self,
        key: SemanticCacheKey,
        snapshot: &SemanticSnapshot,
    ) -> Result<&[UiElement], RefusalCode> {
        if snapshot.binding != key.surface
            || snapshot.topology_revision != key.topology_revision
            || snapshot.window.id != key.window_id
            || (key.process_id.is_some() && snapshot.window.process_id != key.process_id)
        {
            return Err(RefusalCode::StaleContext);
        }
        Ok(self.store_bound(key, elements_from_snapshot(snapshot)))
    }

    /// Look up cached elements strictly matching `expected`.
    ///
    /// - `Ok(None)`: no entry cached for `expected.surface`.
    /// - `Ok(Some(elements))`: exact match on observation, surface, window, and revisions.
    /// - `Err(StaleContext | StaleTarget)`: an entry exists for this surface but is stale.
    pub fn get_bound(
        &self,
        expected: &SemanticCacheKey,
    ) -> Result<Option<&[UiElement]>, RefusalCode> {
        let Some(entry) = self.bound.get(&expected.surface) else {
            return Ok(None);
        };
        entry.key.matches(expected)?;
        Ok(Some(entry.elements.as_slice()))
    }

    /// Look up cached elements matching `expected`, invalidating and returning
    /// a refusal if the stored entry for that surface is stale.
    pub fn get_bound_or_invalidate(
        &mut self,
        expected: &SemanticCacheKey,
    ) -> Result<Option<&[UiElement]>, RefusalCode> {
        let mismatch = match self.bound.get(&expected.surface) {
            None => return Ok(None),
            Some(entry) => entry.key.matches(expected).err(),
        };
        if let Some(code) = mismatch {
            self.bound.remove(&expected.surface);
            return Err(code);
        }
        Ok(self
            .bound
            .get(&expected.surface)
            .map(|entry| entry.elements.as_slice()))
    }

    /// Validate that the cached entry for `expected.surface` still matches `live`.
    pub fn validate_bound(
        &self,
        expected: &SemanticCacheKey,
        live: &SemanticCacheKey,
    ) -> Result<&[UiElement], RefusalCode> {
        expected.matches(live)?;
        let entry = self
            .bound
            .get(&expected.surface)
            .ok_or(RefusalCode::StaleContext)?;
        entry.key.matches(live)?;
        Ok(entry.elements.as_slice())
    }

    /// Find the first non-protected element with bounds whose name matches `query`
    /// (case-insensitive exact match preferred over substring match).
    pub fn find_label_bound(
        &self,
        expected: &SemanticCacheKey,
        query: &str,
    ) -> Result<Option<&UiElement>, RefusalCode> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Ok(None);
        }
        let Some(elements) = self.get_bound(expected)? else {
            return Ok(None);
        };
        let mut partial: Option<&UiElement> = None;
        for element in elements {
            if element.protected || element.bounds.is_none() {
                continue;
            }
            let Some(name) = element.name.as_deref() else {
                continue;
            };
            let candidate = name.trim().to_ascii_lowercase();
            if candidate == needle {
                return Ok(Some(element));
            }
            if partial.is_none() && candidate.contains(&needle) {
                partial = Some(element);
            }
        }
        Ok(partial)
    }

    /// Find a cached element by its traversal node ID, refusing stale entries
    /// and protected controls.
    pub fn find_node_bound(
        &self,
        expected: &SemanticCacheKey,
        node_id: u64,
    ) -> Result<Option<&UiElement>, RefusalCode> {
        let Some(elements) = self.get_bound(expected)? else {
            return Ok(None);
        };
        let Some(element) = elements.iter().find(|el| u64::from(el.id) == node_id) else {
            return Ok(None);
        };
        if element.protected {
            return Err(RefusalCode::ProtectedEntry);
        }
        Ok(Some(element))
    }

    /// Invalidate cached revision-bound entry if surface topology or layout changed.
    /// Returns `true` when an entry was removed.
    pub fn invalidate_if_revision_changed(
        &mut self,
        surface: SurfaceBindingRef,
        topology_revision: u64,
        layout_revision: u64,
    ) -> bool {
        let stale = self.bound.get(&surface).is_some_and(|entry| {
            entry.key.topology_revision != topology_revision
                || entry.key.layout_revision != layout_revision
        });
        if stale {
            self.bound.remove(&surface);
        }
        stale
    }

    /// Invalidate cached revision-bound entry if foreground window or process changed.
    /// Returns `true` when an entry was removed.
    pub fn invalidate_if_foreground_changed(
        &mut self,
        surface: SurfaceBindingRef,
        window_id: &str,
        process_id: Option<u32>,
    ) -> bool {
        let stale = self.bound.get(&surface).is_some_and(|entry| {
            entry.key.window_id != window_id || entry.key.process_id != process_id
        });
        if stale {
            self.bound.remove(&surface);
        }
        stale
    }

    /// Invalidate any revision-bound entry for `surface`.
    pub fn invalidate_surface(&mut self, surface: SurfaceBindingRef) {
        self.bound.remove(&surface);
    }

    /// Invalidate any revision-bound entry belonging to `window_id`.
    pub fn invalidate_window_id(&mut self, window_id: &str) {
        self.bound
            .retain(|_, entry| entry.key.window_id != window_id);
    }

    /// Invalidate the cached elements for a single window (e.g. after a
    /// mutating action, focus change, or UIA structure-changed event).
    pub fn invalidate(&mut self, hwnd: isize) {
        self.entries.remove(&hwnd);
    }

    /// Clear all cached window and revision-bound entries.
    pub fn invalidate_all(&mut self) {
        self.entries.clear();
        self.bound.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len() + self.bound.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.bound.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SURFACE: SurfaceBindingRef = SurfaceBindingRef {
        surface_id: 1,
        binding_generation: 2,
    };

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

    fn key(observation_id: u64, window_id: &str, topo: u64, layout: u64) -> SemanticCacheKey {
        SemanticCacheKey {
            observation_id,
            surface: SURFACE,
            window_id: window_id.into(),
            process_id: Some(77),
            topology_revision: topo,
            layout_revision: layout,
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

    #[test]
    fn bound_cache_hits_on_exact_key_and_refuses_stale_revisions_or_foreground() {
        let mut cache = ElementCache::new();
        let k = key(10, "hwnd-1", 3, 4);
        assert_eq!(cache.get_bound(&k), Ok(None));

        cache.store_bound(k.clone(), vec![elem(1, "Save Changes"), elem(2, "Save")]);
        assert_eq!(cache.get_bound(&k).unwrap().unwrap().len(), 2);

        // Exact label match preferred over substring match.
        let found = cache.find_label_bound(&k, "save").unwrap().unwrap();
        assert_eq!(found.id, 2);
        assert_eq!(cache.find_node_bound(&k, 1).unwrap().unwrap().id, 1);

        // Changed observation ID or window identity refuses as StaleTarget.
        assert_eq!(
            cache.get_bound(&key(11, "hwnd-1", 3, 4)),
            Err(RefusalCode::StaleTarget)
        );
        assert_eq!(
            cache.get_bound(&key(10, "hwnd-2", 3, 4)),
            Err(RefusalCode::StaleTarget)
        );
        let mut diff_pid = k.clone();
        diff_pid.process_id = Some(99);
        assert_eq!(cache.get_bound(&diff_pid), Err(RefusalCode::StaleTarget));

        // Changed topology or layout revision refuses as StaleContext.
        assert_eq!(
            cache.get_bound(&key(10, "hwnd-1", 4, 4)),
            Err(RefusalCode::StaleContext)
        );
        assert_eq!(
            cache.get_bound(&key(10, "hwnd-1", 3, 5)),
            Err(RefusalCode::StaleContext)
        );

        // validate_bound rejects mismatched live key before returning elements.
        assert!(cache.validate_bound(&k, &k).is_ok());
        assert_eq!(
            cache.validate_bound(&k, &key(10, "hwnd-1", 4, 4)),
            Err(RefusalCode::StaleContext)
        );
    }

    #[test]
    fn bound_cache_invalidates_on_revision_and_foreground_change_and_redacts_protected() {
        let mut cache = ElementCache::new();
        let k = key(20, "hwnd-a", 1, 1);
        let mut protected = elem(9, "secret-password");
        protected.protected = true;
        cache.store_bound(k.clone(), vec![protected, elem(3, "OK")]);
        assert_eq!(
            cache.find_node_bound(&k, 9),
            Err(RefusalCode::ProtectedEntry)
        );
        assert_eq!(cache.find_label_bound(&k, "secret"), Ok(None));

        assert!(!cache.invalidate_if_revision_changed(SURFACE, 1, 1));
        assert!(cache.invalidate_if_revision_changed(SURFACE, 2, 1));
        assert!(cache.is_empty());

        cache.store_bound(k.clone(), vec![elem(3, "OK")]);
        assert!(!cache.invalidate_if_foreground_changed(SURFACE, "hwnd-a", Some(77)));
        assert!(cache.invalidate_if_foreground_changed(SURFACE, "hwnd-b", Some(77)));
        assert!(cache.is_empty());

        cache.store_bound(k.clone(), vec![elem(3, "OK")]);
        assert_eq!(
            cache.get_bound_or_invalidate(&key(21, "hwnd-a", 1, 1)),
            Err(RefusalCode::StaleTarget)
        );
        assert_eq!(cache.get_bound(&k), Ok(None));
    }

    #[test]
    fn elements_from_snapshot_suppresses_protected_names_and_bounds() {
        let snapshot = SemanticSnapshot {
            binding: SURFACE,
            sampled_mono_us: 100,
            topology_revision: 5,
            window: WindowIdentity {
                id: "hwnd-9".into(),
                app: Some("editor.exe".into()),
                process_id: Some(77),
                lifetime: None,
            },
            nodes: vec![
                crate::desktop::semantic::SemanticNode {
                    id: 1,
                    parent: None,
                    role: "edit".into(),
                    protected: true,
                    name: Some("must-not-keep".into()),
                    bounds: Some(Rect {
                        x: 1,
                        y: 2,
                        width: 30,
                        height: 20,
                    }),
                },
                crate::desktop::semantic::SemanticNode {
                    id: 2,
                    parent: None,
                    role: "button".into(),
                    protected: false,
                    name: Some("Apply".into()),
                    bounds: Some(Rect {
                        x: 10,
                        y: 40,
                        width: 60,
                        height: 24,
                    }),
                },
            ],
            truncated: false,
        };
        let mut cache = ElementCache::new();
        let k = key(50, "hwnd-9", 5, 1);
        let stored = cache.store_snapshot(k.clone(), &snapshot).unwrap();
        assert_eq!(stored.len(), 2);
        assert!(stored[0].protected);
        assert_eq!(stored[0].name, None);
        assert_eq!(stored[0].bounds, None);
        assert_eq!(stored[1].name.as_deref(), Some("Apply"));

        // Mismatched snapshot identity refuses without inserting.
        assert_eq!(
            cache.store_snapshot(key(50, "hwnd-other", 5, 1), &snapshot),
            Err(RefusalCode::StaleContext)
        );
    }
}
