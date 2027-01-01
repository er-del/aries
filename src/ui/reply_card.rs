//! Adaptive typewriter reply card state adapted from Benson's `HudOverlayManager.cs`.
//!
//! Reveals assistant replies at ~200 characters/sec, reveals instantly when reduced motion
//! is enabled, pauses auto-dismiss while hovered, and tracks temporary Copy feedback state.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

pub const TYPEWRITER_CHARS_PER_SEC: f32 = 200.0;
pub const COPY_FEEDBACK_MS: u64 = 1_600;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypewriterReplyState {
    pub full_text: String,
    pub revealed_chars: usize,
    pub hovered: bool,
    pub copy_feedback_remaining_ms: u64,
    pub action_label: String,
}

impl TypewriterReplyState {
    pub fn set_text(
        &mut self,
        text: impl Into<String>,
        action_label: impl Into<String>,
        reduce_motion: bool,
    ) {
        self.full_text = text.into();
        self.action_label = action_label.into();
        let total = self.full_text.chars().count();
        self.revealed_chars = if reduce_motion { total } else { 0 };
    }

    pub fn visible_text(&self) -> String {
        self.full_text.chars().take(self.revealed_chars).collect()
    }

    pub fn is_complete(&self) -> bool {
        self.revealed_chars >= self.full_text.chars().count()
    }

    pub fn tick(&mut self, delta_ms: u64, reduce_motion: bool) {
        let total = self.full_text.chars().count();
        if reduce_motion {
            self.revealed_chars = total;
        } else if self.revealed_chars < total {
            let step = ((delta_ms as f32 / 1000.0) * TYPEWRITER_CHARS_PER_SEC).ceil() as usize;
            self.revealed_chars = (self.revealed_chars + step.max(1)).min(total);
        }
        self.copy_feedback_remaining_ms = self.copy_feedback_remaining_ms.saturating_sub(delta_ms);
    }

    pub fn mark_copied(&mut self) {
        self.copy_feedback_remaining_ms = COPY_FEEDBACK_MS;
    }

    pub fn copy_label(&self) -> &'static str {
        if self.copy_feedback_remaining_ms > 0 {
            "Copied"
        } else {
            "Copy"
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveals_progressively_and_instant_with_reduce_motion() {
        let mut r = TypewriterReplyState::default();
        r.set_text("Hello world from Aries", "", false);
        assert_eq!(r.visible_text(), "");
        r.tick(50, false);
        assert_eq!(r.revealed_chars, 10);
        r.tick(200, false);
        assert!(r.is_complete());
        assert_eq!(r.visible_text(), "Hello world from Aries");

        r.mark_copied();
        assert_eq!(r.copy_label(), "Copied");
        r.tick(COPY_FEEDBACK_MS, false);
        assert_eq!(r.copy_label(), "Copy");

        r.set_text("Instant reply", "", true);
        assert!(r.is_complete());
    }
}
