//! Retained HUD surface snapshot and capture exclusion state.
//! Never affects `WDA_EXCLUDEFROMCAPTURE` or AI/MCP/review observations.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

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

/// Snapshot of the click-through Aries overlay cursor (excluded from capture).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AriesCursorSnapshot {
    pub x: i32,
    pub y: i32,
    pub clicking: bool,
    pub typing: bool,
    pub scale_factor: f32,
}

/// Click-through target highlight shown before Aries acts (or in guide-only mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionHighlight {
    pub rect: Rect,
    /// When true, show the highlight/cursor as guidance only without clicking.
    pub guide_only: bool,
}

struct State {
    exclusion: Option<Exclusion>,
    snapshot: Option<Arc<HudSnapshot>>,
    full_mode: bool,
    aries_cursor: Option<AriesCursorSnapshot>,
    last_cursor: Option<(AriesCursorSnapshot, Instant)>,
    highlight: Option<ActionHighlight>,
}

static HUD: Mutex<State> = Mutex::new(State {
    exclusion: None,
    snapshot: None,
    full_mode: false,
    aries_cursor: None,
    last_cursor: None,
    highlight: None,
});

static CURSOR_MOTION_TRAILS: AtomicBool = AtomicBool::new(true);
static CURSOR_GLIDE_MS: AtomicU64 = AtomicU64::new(60);
static BORROWING_REAL_MOUSE: AtomicBool = AtomicBool::new(false);

/// Mark whether Aries is temporarily borrowing the user's real OS mouse pointer
/// (after explicit user consent for a `NotSupported` control). While true, the
/// Aries cursor overlay hides completely (`proximity_alpha == 0.0`).
pub fn set_borrowing_real_mouse(borrowing: bool) {
    BORROWING_REAL_MOUSE.store(borrowing, Ordering::Release);
}

/// Return true when Aries is temporarily borrowing the user's real OS pointer.
pub fn borrowing_real_mouse() -> bool {
    BORROWING_REAL_MOUSE.load(Ordering::Acquire)
}

/// Enable or disable the tapered ice-blue cursor ribbon trail.
pub fn set_cursor_motion_trails(enabled: bool) {
    CURSOR_MOTION_TRAILS.store(enabled, Ordering::Release);
}

/// Return whether cursor motion trails are enabled (default: true).
pub fn cursor_motion_trails_enabled() -> bool {
    CURSOR_MOTION_TRAILS.load(Ordering::Acquire)
}

/// Maximum allowed cursor glide duration in milliseconds.
pub const MAX_CURSOR_GLIDE_MS: u64 = 150;

/// Set the cursor glide duration in milliseconds (0 = Instant, 60 = Fast, 120 = Smooth, capped at 150).
pub fn set_cursor_glide_ms(ms: u64) {
    CURSOR_GLIDE_MS.store(ms.min(MAX_CURSOR_GLIDE_MS), Ordering::Release);
}

/// Return the active cursor glide duration in milliseconds.
pub fn cursor_glide_ms() -> u64 {
    CURSOR_GLIDE_MS.load(Ordering::Acquire)
}

/// Publish or hide the click-through highlight box showing where Aries will act.
pub fn set_action_highlight(highlight: Option<ActionHighlight>) {
    HUD.lock().unwrap().highlight = highlight;
}

/// Return the active click-through action highlight, if any.
pub fn action_highlight() -> Option<ActionHighlight> {
    HUD.lock().unwrap().highlight
}

/// Publish or hide the Aries cursor drawn in the click-through overlay.
pub fn set_aries_cursor(cursor: Option<AriesCursorSnapshot>) {
    let mut hud = HUD.lock().unwrap();
    if let Some(seen) = cursor.or(hud.aries_cursor) {
        hud.last_cursor = Some((seen, Instant::now()));
    }
    hud.aries_cursor = cursor;
}

/// How long the drawn cursor stays on screen after an action hides it.
const CURSOR_LINGER: Duration = Duration::from_millis(1500);

/// Cursor to draw: the active one, or the last one for a short time after it
/// was hidden, so quick actions stay visible and the next one can glide.
pub fn aries_cursor_for_overlay() -> Option<AriesCursorSnapshot> {
    let hud = HUD.lock().unwrap();
    hud.aries_cursor.or_else(|| {
        let (last, at) = hud.last_cursor?;
        let age = at.elapsed();
        (age < CURSOR_LINGER).then(|| AriesCursorSnapshot {
            clicking: last.clicking && age < Duration::from_millis(100),
            typing: false,
            ..last
        })
    })
}

/// Return the active Aries cursor snapshot, if any.
pub fn aries_cursor() -> Option<AriesCursorSnapshot> {
    HUD.lock().unwrap().aries_cursor
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_glide_ms_is_clamped_to_150_ms() {
        let prev = cursor_glide_ms();
        set_cursor_glide_ms(500);
        assert_eq!(cursor_glide_ms(), MAX_CURSOR_GLIDE_MS);
        set_cursor_glide_ms(60);
        assert_eq!(cursor_glide_ms(), 60);
        set_cursor_glide_ms(0);
        assert_eq!(cursor_glide_ms(), 0);
        set_cursor_glide_ms(prev);
    }
}
