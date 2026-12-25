//! Lock-free physical-input attestation gate driven by Win32 `WH_KEYBOARD_LL`
//! and `WH_MOUSE_LL` hooks.
//!
//! Used to enforce that **Enable Full** and **Allow once** ONLY accept real
//! physical keyboard or mouse presses — never injected events, synthetic input,
//! or UI Automation invocation from any process.

use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

/// Maximum age of a real physical press accepted for privileged UI confirmations.
pub const PHYSICAL_INPUT_WINDOW_MS: u64 = 500;

static EPOCH: OnceLock<Instant> = OnceLock::new();
static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST_PHYSICAL_PRESS_MS: AtomicU64 = AtomicU64::new(0);
static LAST_INJECTED_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    let start = EPOCH.get_or_init(Instant::now);
    // Start at 1 so 0 means "never observed".
    start.elapsed().as_millis().saturating_add(1) as u64
}

/// Mark whether the low-level physical-input hooks are currently installed and live.
pub fn set_hook_active(active: bool) {
    HOOK_ACTIVE.store(active, Ordering::Release);
}

/// Returns true only when Win32 low-level input hooks are actively monitoring input.
pub fn is_hook_active() -> bool {
    HOOK_ACTIVE.load(Ordering::Acquire)
}

/// Record a verified real physical key-down or mouse-button-down event from the OS hook.
pub fn record_physical_press() {
    LAST_PHYSICAL_PRESS_MS.store(now_ms(), Ordering::Release);
}

/// Record an injected or external-synthetic event so it supersedes any prior physical press.
pub fn record_injected_event() {
    LAST_INJECTED_MS.store(now_ms(), Ordering::Release);
}

/// Pure validator for deterministic unit tests.
pub fn check_physical_window(
    hook_active: bool,
    last_physical_ms: u64,
    last_injected_ms: u64,
    current_ms: u64,
    max_age_ms: u64,
) -> bool {
    if !hook_active || last_physical_ms == 0 {
        return false;
    }
    if last_injected_ms >= last_physical_ms {
        return false;
    }
    current_ms.saturating_sub(last_physical_ms) <= max_age_ms
}

/// Returns true ONLY if:
/// 1. The low-level physical-input hooks are active,
/// 2. A real physical key/button press happened within `max_age_ms`, and
/// 3. No injected/synthetic event arrived at or after that physical press.
pub fn is_recent_physical_input(max_age_ms: u64) -> bool {
    check_physical_window(
        HOOK_ACTIVE.load(Ordering::Acquire),
        LAST_PHYSICAL_PRESS_MS.load(Ordering::Acquire),
        LAST_INJECTED_MS.load(Ordering::Acquire),
        now_ms(),
        max_age_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_when_hook_inactive_or_never_pressed() {
        assert!(!check_physical_window(false, 100, 0, 120, 500));
        assert!(!check_physical_window(true, 0, 0, 120, 500));
    }

    #[test]
    fn refuses_injected_or_stale_input_and_accepts_fresh_physical_press() {
        // Fresh real physical press -> allowed
        assert!(check_physical_window(true, 1000, 500, 1150, 500));
        // Injected event came at same time or after physical -> refused
        assert!(!check_physical_window(true, 1000, 1000, 1150, 500));
        assert!(!check_physical_window(true, 1000, 1050, 1150, 500));
        // Stale physical press (older than window, e.g. UIA invoke with no click) -> refused
        assert!(!check_physical_window(true, 1000, 0, 1600, 500));
    }
}
