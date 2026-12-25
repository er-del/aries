//! Retained HUD surface snapshot and capture exclusion state.
//! Never affects `WDA_EXCLUDEFROMCAPTURE` or AI/MCP/review observations.

use std::sync::{Arc, Mutex};

use tiny_skia::Pixmap;

use crate::desktop::Rect;

/// What a monitor capture omits. Passive marks are already in CAPTUREBLT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exclusion {
    All,
    TrustedOnly,
    None,
    Mixed,
}

impl Exclusion {
    /// Probe real pixels only after all three protected HWNDs read back WDA.
    pub fn verify(affinity: [bool; 3], pixels_excluded: impl FnOnce() -> bool) -> Self {
        match affinity {
            [true, true, true] if pixels_excluded() => Self::All,
            [false, false, false] => Self::None,
            _ => Self::Mixed,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HudSnapshot {
    pub workspace: Rect,
    pub pill: Option<(Rect, Pixmap)>,
    pub panel: Option<(Rect, Pixmap)>,
    pub canvas: Option<(Rect, Pixmap)>,
}

struct State {
    exclusion: Option<Exclusion>,
    snapshot: Option<Arc<HudSnapshot>>,
    full_mode: bool,
}

static HUD: Mutex<State> = Mutex::new(State {
    exclusion: None,
    snapshot: None,
    full_mode: false,
});

/// Update the visible Full-mode indicator flag read by the overlay and UI.
pub fn set_full_mode_indicator(active: bool) {
    HUD.lock().unwrap().full_mode = active;
}

/// Return true when Aries is currently operating in Full permission mode.
pub fn full_mode_active() -> bool {
    HUD.lock().unwrap().full_mode
}

pub fn overlay_excluded() -> Option<bool> {
    HUD.lock().unwrap().exclusion.map(|e| e == Exclusion::All)
}

pub fn clean_recording() -> bool {
    false
}

pub fn current() -> Option<Arc<HudSnapshot>> {
    HUD.lock().unwrap().snapshot.clone()
}

pub fn update(
    _workspace: Rect,
    exclusion: Exclusion,
    _pill: Option<(Rect, &Pixmap)>,
    _panel: Option<(Rect, &Pixmap)>,
    _clear_panel: bool,
    _canvas: Option<(Rect, &Pixmap)>,
) {
    HUD.lock().unwrap().exclusion = Some(exclusion);
}

pub fn clear() {
    let mut hud = HUD.lock().unwrap();
    hud.exclusion = None;
    hud.snapshot = None;
}
