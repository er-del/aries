//! Command bar history & undo chip state adapted from Benson's `StatusPillWindow.cs`.
//!
//! Provides:
//! - 30-item Up/Down command history with live draft preservation.
//! - Undo chip countdown progress (`0.0..=1.0`) for reversing the last reversible action.
//! - Answer visual state (`None`, `Yes`, `No`) driving `TickBadge`.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

pub const MAX_COMMAND_HISTORY: usize = 30;
pub const UNDO_CHIP_DEFAULT_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuestionAnswer {
    #[default]
    None,
    Yes,
    No,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandHistory {
    entries: Vec<String>,
    cursor: Option<usize>,
    draft_before: String,
}

impl CommandHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, command: &str) {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.entries.last().map(String::as_str) != Some(trimmed) {
            if self.entries.len() >= MAX_COMMAND_HISTORY {
                self.entries.remove(0);
            }
            self.entries.push(trimmed.to_owned());
        }
        self.reset_cursor();
    }

    pub fn reset_cursor(&mut self) {
        self.cursor = None;
        self.draft_before.clear();
    }

    pub fn step_up(&mut self, current_input: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let next = match self.cursor {
            None => {
                self.draft_before = current_input.to_owned();
                self.entries.len() - 1
            }
            Some(0) => 0,
            Some(idx) => idx - 1,
        };
        self.cursor = Some(next);
        self.entries.get(next).cloned()
    }

    pub fn step_down(&mut self) -> Option<String> {
        let cur = self.cursor?;
        if cur + 1 < self.entries.len() {
            let next = cur + 1;
            self.cursor = Some(next);
            self.entries.get(next).cloned()
        } else {
            self.cursor = None;
            Some(std::mem::take(&mut self.draft_before))
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Countdown chip shown briefly after a reversible action so the user can press Undo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UndoChipState {
    pub visible: bool,
    pub summary: String,
    pub elapsed_ms: u64,
    pub duration_ms: u64,
    pub undone: bool,
}

impl UndoChipState {
    pub fn show(summary: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            visible: true,
            summary: summary.into(),
            elapsed_ms: 0,
            duration_ms: duration_ms.max(500),
            undone: false,
        }
    }

    /// Remaining fraction in `0.0..=1.0` for the shrinking progress hairline.
    pub fn remaining_fraction(&self) -> f32 {
        if !self.visible || self.duration_ms == 0 {
            return 0.0;
        }
        let rem = self.duration_ms.saturating_sub(self.elapsed_ms) as f32;
        (rem / self.duration_ms as f32).clamp(0.0, 1.0)
    }

    /// Advance timer; returns `true` if the chip expired and should hide.
    pub fn tick(&mut self, delta_ms: u64) -> bool {
        if !self.visible {
            return false;
        }
        self.elapsed_ms = self.elapsed_ms.saturating_add(delta_ms);
        if self.elapsed_ms >= self.duration_ms {
            self.visible = false;
            true
        } else {
            false
        }
    }

    pub fn mark_undone(&mut self) {
        self.undone = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_steps_up_down_and_preserves_draft() {
        let mut h = CommandHistory::new();
        h.push("open notepad");
        h.push("open chrome");
        h.push("open chrome"); // dedupe consecutive
        assert_eq!(h.len(), 2);

        assert_eq!(h.step_up("my draft"), Some("open chrome".into()));
        assert_eq!(h.step_up("ignored"), Some("open notepad".into()));
        assert_eq!(h.step_up("ignored"), Some("open notepad".into()));
        assert_eq!(h.step_down(), Some("open chrome".into()));
        assert_eq!(h.step_down(), Some("my draft".into()));
        assert_eq!(h.step_down(), None);
    }

    #[test]
    fn history_caps_at_thirty_and_undo_chip_counts_down() {
        let mut h = CommandHistory::new();
        for i in 0..35 {
            h.push(&format!("cmd {i}"));
        }
        assert_eq!(h.len(), MAX_COMMAND_HISTORY);

        let mut undo = UndoChipState::show("Moved report.pdf", 2000);
        assert_eq!(undo.remaining_fraction(), 1.0);
        assert!(!undo.tick(1000));
        assert!((undo.remaining_fraction() - 0.5).abs() < 1e-4);
        assert!(undo.tick(1000));
        assert!(!undo.visible);
    }
}
