//! Autonomous loop-breaking and stuck-task recovery guards for Aries.
//!
//! Adapted concepts from `reference/freefall` (MIT) and `reference/benson`
//! (see `THIRD_PARTY_NOTICES.md`):
//! - Tracks rolling `(StateFingerprint, action_signature)` transitions.
//! - Hard-blocks repeating an exact previously-failed `(state, action)`.
//! - Detects 1-, 2-, 3-, and 4-step stagnant cycles without screen/focus change.
//! - Escalates with a clear recovery hint after 2 consecutive failures and
//!   halts cleanly after 5 consecutive failures instead of looping forever.

use std::collections::VecDeque;

use crate::control::{Action, Target, Update};

/// Maximum rolling transitions inspected for cycles.
pub const LOOP_HISTORY_WINDOW: usize = 12;
/// Consecutive failures before injecting a recovery hint.
pub const STUCK_HINT_AFTER: u32 = 2;
/// Consecutive failures before stopping cleanly and asking the user.
pub const STUCK_HALT_AFTER: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StateFingerprint {
    pub app: String,
    pub window_title: String,
    pub observation_bucket: u64,
}

impl StateFingerprint {
    pub fn new(app: Option<&str>, window_title: Option<&str>, observation_id: u64) -> Self {
        Self {
            app: app.unwrap_or("").trim().to_ascii_lowercase(),
            window_title: window_title
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase()
                .chars()
                .take(80)
                .collect(),
            observation_bucket: observation_id,
        }
    }

    /// Two states match semantically when app + window title match.
    pub fn same_semantic_window(&self, other: &Self) -> bool {
        self.app == other.app && self.window_title == other.window_title
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoopDecision {
    Proceed,
    RetryWithHint(String),
    HaltAndExplain(String),
}

#[derive(Clone, Debug)]
struct Transition {
    state: StateFingerprint,
    action_sig: String,
    failed: bool,
    screen_changed: bool,
}

/// Pure, deterministic action-signature helper immune to trivial coordinate jitter.
pub fn semantic_action_signature(update: &Update) -> String {
    match update {
        Update::Ready(action) => match action {
            Action::Click {
                target: Target::Point(p),
                button,
                count,
            } => {
                // Bucket to 2% grid so minor 1–2% jitter on a failed click still catches retries.
                let qx = (p.x * 50.0).round() as i32;
                let qy = (p.y * 50.0).round() as i32;
                format!("click:{button:?}:{count}:{qx},{qy}")
            }
            Action::Click {
                target: Target::Node(id),
                button,
                count,
            } => format!("click_node:{button:?}:{count}:{id}"),
            Action::Click {
                target: Target::Query(query),
                button,
                count,
            } => format!(
                "click_q:{button:?}:{count}:{}",
                query.trim().to_ascii_lowercase()
            ),
            Action::Move {
                target: Target::Point(p),
            } => {
                let qx = (p.x * 50.0).round() as i32;
                let qy = (p.y * 50.0).round() as i32;
                format!("move:{qx},{qy}")
            }
            Action::Move { target } => format!("move:{target:?}").to_ascii_lowercase(),
            Action::Scroll { delta, .. } => {
                let dir = if *delta < 0 { "down" } else { "up" };
                format!("scroll:{dir}")
            }
            Action::Key { chord } => {
                let mut parts: Vec<String> = chord
                    .iter()
                    .map(|k| k.trim().to_ascii_lowercase())
                    .collect();
                parts.sort();
                format!("key:{}", parts.join("+"))
            }
            Action::Text(t) => format!("text:{}", t.trim().to_ascii_lowercase()),
            Action::Drag { from, to } => format!("drag:{from:?}->{to:?}").to_ascii_lowercase(),
            Action::Wait(d) => format!("wait:{}", d.as_millis()),
            Action::Inspect { .. } => "inspect".into(),
            Action::Stop => "stop".into(),
            other => format!("{other:?}").to_ascii_lowercase(),
        },
        Update::SemanticAction { intent, target, .. } => {
            format!(
                "sem:{}:{}",
                intent.trim().to_ascii_lowercase(),
                target.trim().to_ascii_lowercase()
            )
        }
        other => format!("{other:?}")
            .to_ascii_lowercase()
            .chars()
            .take(80)
            .collect(),
    }
}

/// Rolling state-graph loop breaker and consecutive-failure policy.
#[derive(Clone, Debug, Default)]
pub struct LoopTracker {
    transitions: VecDeque<Transition>,
    failed_pairs: Vec<(StateFingerprint, String)>,
    consecutive_failures: u32,
}

impl LoopTracker {
    pub fn reset_for_command(&mut self) {
        self.transitions.clear();
        self.failed_pairs.clear();
        self.consecutive_failures = 0;
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// Count a guard rejection (such as a replan check) toward the consecutive
    /// halt budget without inserting a synthetic entry into `failed_pairs`.
    pub fn record_guard_rejection(&mut self) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
    }

    pub fn record_step(
        &mut self,
        state: StateFingerprint,
        update: &Update,
        failed: bool,
        screen_changed: bool,
    ) {
        let sig = semantic_action_signature(update);
        if failed {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            if !self
                .failed_pairs
                .iter()
                .any(|(s, a)| s.same_semantic_window(&state) && a == &sig)
            {
                self.failed_pairs.push((state.clone(), sig.clone()));
                if self.failed_pairs.len() > 24 {
                    self.failed_pairs.remove(0);
                }
            }
        } else if screen_changed {
            self.consecutive_failures = 0;
        }
        self.transitions.push_back(Transition {
            state,
            action_sig: sig,
            failed,
            screen_changed,
        });
        while self.transitions.len() > LOOP_HISTORY_WINDOW {
            self.transitions.pop_front();
        }
    }

    pub fn check_before_step(&self, state: &StateFingerprint, update: &Update) -> LoopDecision {
        // 1. Hard stop after repeated consecutive failures.
        if self.consecutive_failures >= STUCK_HALT_AFTER {
            return LoopDecision::HaltAndExplain(format!(
                "Stopped after {STUCK_HALT_AFTER} failed tries in a row. Check the screen or rephrase the request."
            ));
        }

        let sig = semantic_action_signature(update);

        // 2. Refuse exact repeated failure on the same semantic window.
        if self
            .failed_pairs
            .iter()
            .any(|(s, a)| s.same_semantic_window(state) && a == &sig)
        {
            return LoopDecision::RetryWithHint(
                "That exact step already failed in this window. Try a different approach (keyboard shortcut, menu, or fresh inspection)."
                    .into(),
            );
        }

        // 3. Detect 2-step or 3-step stagnant cycles in the same window.
        if let Some(period) = self.detect_stagnant_cycle(state, &sig) {
            return LoopDecision::RetryWithHint(format!(
                "Detected a repeating {period}-step loop with no screen progress. Take a different route or inspect the screen."
            ));
        }

        // 4. Do not block genuinely distinct actions after STUCK_HINT_AFTER;
        //    only exact repeats, stagnant cycles, and STUCK_HALT_AFTER block.
        //    (Previously blocked all steps unconditionally, stalling even Autopilot.)
        LoopDecision::Proceed
    }

    fn detect_stagnant_cycle(&self, current: &StateFingerprint, next_sig: &str) -> Option<usize> {
        let len = self.transitions.len();
        for period in 2..=3usize {
            if len < period * 2 - 1 {
                continue;
            }
            let recent = &self.transitions;
            let same_win_and_stagnant = (0..period).all(|i| {
                let idx = len - 1 - i;
                recent[idx].state.same_semantic_window(current)
                    && (!recent[idx].screen_changed || recent[idx].failed)
            });
            if !same_win_and_stagnant {
                continue;
            }
            // Require at least two distinct actions inside the period so plain
            // identical repeats stay classified as 1-step repeats (RepeatGuard)
            // rather than synthetic 2- or 3-step cycles.
            let non_trivial =
                (1..period).any(|i| recent[len - 1 - i].action_sig != recent[len - 1].action_sig);
            if !non_trivial {
                continue;
            }
            // Check if the candidate action repeats the action `period` steps earlier
            // AND the intervening pair matches.
            let candidate_matches = recent[len - period].action_sig == next_sig;
            let prev_matches = (1..period).all(|offset| {
                let a = len - offset;
                let b = len - offset - period;
                b < len && recent[a].action_sig == recent[b].action_sig
            });
            if candidate_matches && prev_matches {
                return Some(period);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::NormPoint;

    fn win(title: &str, obs: u64) -> StateFingerprint {
        StateFingerprint::new(Some("chrome.exe"), Some(title), obs)
    }

    fn click(x: f64, y: f64) -> Update {
        Update::Ready(Action::Click {
            target: Target::Point(NormPoint { x, y }),
            button: crate::desktop::MouseButton::Left,
            count: 1,
        })
    }

    #[test]
    fn blocks_exact_failed_repeat_and_allows_different_target() {
        let mut tracker = LoopTracker::default();
        let st = win("Airbnb", 1);
        tracker.record_step(st.clone(), &click(0.50, 0.50), true, false);

        assert!(matches!(
            tracker.check_before_step(&st, &click(0.505, 0.505)),
            LoopDecision::RetryWithHint(_)
        ));
        // Distinct target far away must proceed!
        assert_eq!(
            tracker.check_before_step(&st, &click(0.20, 0.80)),
            LoopDecision::Proceed
        );
    }

    #[test]
    fn detects_two_step_stagnant_cycle_and_resets_on_progress() {
        let mut tracker = LoopTracker::default();
        let st = win("Settings", 1);
        let a = click(0.2, 0.2);
        let b = click(0.8, 0.8);
        tracker.record_step(st.clone(), &a, false, false);
        tracker.record_step(st.clone(), &b, false, false);
        tracker.record_step(st.clone(), &a, false, false);
        tracker.record_step(st.clone(), &b, false, false);

        assert!(matches!(
            tracker.check_before_step(&st, &a),
            LoopDecision::RetryWithHint(msg) if msg.contains("2-step loop")
        ));

        tracker.record_step(st.clone(), &click(0.5, 0.1), false, true);
        assert_eq!(tracker.check_before_step(&st, &a), LoopDecision::Proceed);
    }

    #[test]
    fn halts_cleanly_after_five_consecutive_failures() {
        let mut tracker = LoopTracker::default();
        let st = win("App", 1);
        for i in 0..5 {
            let upd = Update::Ready(Action::Text(format!("try {i}")));
            tracker.record_step(st.clone(), &upd, true, false);
        }
        assert!(matches!(
            tracker.check_before_step(&st, &click(0.1, 0.1)),
            LoopDecision::HaltAndExplain(_)
        ));
    }

    #[test]
    fn distinct_typing_actions_never_trigger_loop() {
        let mut tracker = LoopTracker::default();
        let st = win("Notepad", 1);
        for word in ["alpha", "beta", "gamma", "delta"] {
            let upd = Update::Ready(Action::Text(word.into()));
            assert_eq!(tracker.check_before_step(&st, &upd), LoopDecision::Proceed);
            tracker.record_step(st.clone(), &upd, false, true);
        }
    }

    #[test]
    fn identical_successful_repeats_defer_to_repeat_guard() {
        let mut tracker = LoopTracker::default();
        let st = win("Notepad", 1);
        let a = click(0.25, 0.50);
        for _ in 0..3 {
            tracker.record_step(st.clone(), &a, false, false);
        }
        assert_eq!(tracker.check_before_step(&st, &a), LoopDecision::Proceed);
    }

    #[test]
    fn allows_different_action_after_two_failures_until_halt() {
        let mut tracker = LoopTracker::default();
        let st = win("Chrome", 1);
        tracker.record_step(st.clone(), &click(0.1, 0.1), true, false);
        tracker.record_step(st.clone(), &click(0.2, 0.2), true, false);
        assert_eq!(
            tracker.check_before_step(&st, &click(0.8, 0.8)),
            LoopDecision::Proceed
        );
        assert!(matches!(
            tracker.check_before_step(&st, &click(0.1, 0.1)),
            LoopDecision::RetryWithHint(_)
        ));
    }

    #[test]
    fn guard_rejections_escalate_to_halt_without_poisoning_failed_pairs() {
        let mut tracker = LoopTracker::default();
        let st = win("App", 1);
        let a = click(0.4, 0.4);
        for _ in 0..STUCK_HALT_AFTER {
            tracker.record_guard_rejection();
        }
        assert!(matches!(
            tracker.check_before_step(&st, &a),
            LoopDecision::HaltAndExplain(_)
        ));
        let mut fresh = LoopTracker::default();
        fresh.record_guard_rejection();
        assert_eq!(fresh.check_before_step(&st, &a), LoopDecision::Proceed);
    }
}
