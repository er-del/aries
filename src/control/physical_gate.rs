//! Lock-free physical-input attestation gate driven by Win32 `WH_KEYBOARD_LL`
//! and `WH_MOUSE_LL` hooks.
//!
//! Used to enforce that **Enable Full** and **Allow once** ONLY accept real
//! physical keyboard or mouse presses — never injected events, synthetic input,
//! or UI Automation invocation from any process.

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

/// Maximum age of a real physical press accepted for privileged UI confirmations.
pub const PHYSICAL_INPUT_WINDOW_MS: u64 = 500;

/// Quiet window after a real physical key press before Aries resumes typing/acting.
pub const USER_TYPING_QUIET_MS: u64 = 1200;

type WaitingNotifier = Arc<dyn Fn(bool) + Send + Sync>;

static EPOCH: OnceLock<Instant> = OnceLock::new();
static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST_PHYSICAL_PRESS_MS: AtomicU64 = AtomicU64::new(0);
static LAST_PHYSICAL_KEY_MS: AtomicU64 = AtomicU64::new(0);
static LAST_INJECTED_MS: AtomicU64 = AtomicU64::new(0);
static WAITING_FOR_USER: AtomicBool = AtomicBool::new(false);
static MOUSE_PAUSES: AtomicBool = AtomicBool::new(false);
static KEYBOARD_PAUSES: AtomicBool = AtomicBool::new(false);
static WAITING_NOTIFIER: OnceLock<Mutex<Option<WaitingNotifier>>> = OnceLock::new();

/// Set whether physical mouse input pauses Aries (default: false).
pub fn set_mouse_pauses(enabled: bool) {
    MOUSE_PAUSES.store(enabled, Ordering::Release);
}

/// Return whether physical mouse input pauses Aries.
pub fn mouse_pauses() -> bool {
    MOUSE_PAUSES.load(Ordering::Acquire)
}

/// Set whether physical keyboard input pauses Aries (default: false).
pub fn set_keyboard_pauses(enabled: bool) {
    KEYBOARD_PAUSES.store(enabled, Ordering::Release);
}

/// Return whether physical keyboard input pauses Aries.
pub fn keyboard_pauses() -> bool {
    KEYBOARD_PAUSES.load(Ordering::Acquire)
}

/// Update both interrupt pause preferences at once.
pub fn set_pause_settings(mouse: bool, keyboard: bool) {
    set_mouse_pauses(mouse);
    set_keyboard_pauses(keyboard);
}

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

/// Record a real physical non-stop, non-Escape key press from the user (never Aries's
/// own synthetic keys). Used so Aries waits while the user is typing.
pub fn record_physical_key() {
    LAST_PHYSICAL_KEY_MS.store(now_ms(), Ordering::Release);
}

/// Clear the recorded user typing timestamp (used on stop/resume and tests).
pub fn clear_physical_key() {
    LAST_PHYSICAL_KEY_MS.store(0, Ordering::Release);
}

/// Pure validator checking whether the user has typed within `quiet_ms`.
pub fn check_user_typing(last_physical_key_ms: u64, current_ms: u64, quiet_ms: u64) -> bool {
    last_physical_key_ms != 0 && current_ms.saturating_sub(last_physical_key_ms) < quiet_ms
}

/// Returns true when the user pressed a real physical key within `quiet_ms`.
pub fn is_user_typing_within(quiet_ms: u64) -> bool {
    check_user_typing(
        LAST_PHYSICAL_KEY_MS.load(Ordering::Acquire),
        now_ms(),
        quiet_ms,
    )
}

/// Install a callback notified whenever Aries enters or leaves "Waiting for you".
pub fn set_waiting_notifier(cb: Option<Arc<dyn Fn(bool) + Send + Sync>>) {
    let slot = WAITING_NOTIFIER.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = cb;
    }
}

/// Update the "Waiting for you" status and notify any listener on transition.
pub fn set_waiting_for_user(waiting: bool) {
    let prev = WAITING_FOR_USER.swap(waiting, Ordering::AcqRel);
    if prev != waiting
        && let Some(slot) = WAITING_NOTIFIER.get()
        && let Ok(guard) = slot.lock()
        && let Some(cb) = guard.as_ref().cloned()
    {
        drop(guard);
        cb(waiting);
    }
}

/// Returns true while Aries is waiting for the user to finish typing or return to the target window.
pub fn is_waiting_for_user() -> bool {
    WAITING_FOR_USER.load(Ordering::Acquire)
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

    #[test]
    fn user_typing_quiet_window_waits_then_allows_continuation() {
        // Never typed -> safe
        assert!(!check_user_typing(0, 5000, USER_TYPING_QUIET_MS));
        // Typed 200 ms ago -> wait
        assert!(check_user_typing(1000, 1200, USER_TYPING_QUIET_MS));
        // Typed exactly quiet_ms ago -> safe to continue automatically
        assert!(!check_user_typing(1000, 2200, USER_TYPING_QUIET_MS));
        assert!(!check_user_typing(1000, 3500, USER_TYPING_QUIET_MS));
    }
}
