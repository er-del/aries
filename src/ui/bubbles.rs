//! WhatsApp-style compact chat bubbles (2-5 words enforced) and smart placement.

use std::time::{Duration, Instant};

use crate::desktop::Rect;

/// Hard upper bound on words displayed inside a floating bubble.
pub const MAX_BUBBLE_WORDS: usize = 5;

/// Default lifetime of an informational bubble before fading out when unhovered.
pub const DEFAULT_BUBBLE_FADE_MS: u64 = 3_500;

/// Padding between a bubble and the anchor or avoided rects (logical pixels).
pub const BUBBLE_GAP_PX: i32 = 12;

/// Side of the conversation a bubble belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BubbleSide {
    /// Spoken/typed by the user (aligned right).
    UserRight,
    /// Reply/status from Aries (aligned left).
    AriesLeft,
}

/// Visual/behavioral category for a floating bubble.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BubbleKind {
    Info,
    AskYesNo,
    WaitCountdown,
}

/// A compact floating message bubble whose text is always clamped to at most 5 words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bubble {
    pub side: BubbleSide,
    pub text: String,
    pub kind: BubbleKind,
}

impl Bubble {
    pub fn new(side: BubbleSide, text: &str, kind: BubbleKind) -> Self {
        Self {
            side,
            text: clamp_bubble_words(text),
            kind,
        }
    }

    pub fn info(side: BubbleSide, text: &str) -> Self {
        Self::new(side, text, BubbleKind::Info)
    }

    pub fn ask(text: &str) -> Self {
        Self::new(BubbleSide::AriesLeft, text, BubbleKind::AskYesNo)
    }

    pub fn wait(text: &str) -> Self {
        Self::new(BubbleSide::AriesLeft, text, BubbleKind::WaitCountdown)
    }
}

/// Clamp arbitrary text to at most [`MAX_BUBBLE_WORDS`] whitespace-separated words.
/// Preserves short phrases such as `"Done ✓"` and `"Which file?"` verbatim.
pub fn clamp_bubble_words(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= MAX_BUBBLE_WORDS {
        return words.join(" ");
    }
    words[..MAX_BUBBLE_WORDS].join(" ")
}

/// Returns true if two rectangles overlap (strictly intersecting area).
pub fn rects_overlap(a: Rect, b: Rect) -> bool {
    let a_right = a.x.saturating_add(a.width as i32);
    let a_bottom = a.y.saturating_add(a.height as i32);
    let b_right = b.x.saturating_add(b.width as i32);
    let b_bottom = b.y.saturating_add(b.height as i32);
    a.x < b_right && a_right > b.x && a.y < b_bottom && a_bottom > b.y
}

fn clamp_to_work_area(pos: (i32, i32), size: (i32, i32), work_area: Rect) -> (i32, i32) {
    let max_x = work_area
        .x
        .saturating_add(work_area.width as i32)
        .saturating_sub(size.0)
        .max(work_area.x);
    let max_y = work_area
        .y
        .saturating_add(work_area.height as i32)
        .saturating_sub(size.1)
        .max(work_area.y);
    (
        pos.0.clamp(work_area.x, max_x),
        pos.1.clamp(work_area.y, max_y),
    )
}

fn overlaps_any(rect: Rect, avoid_rects: &[Rect]) -> bool {
    avoid_rects.iter().copied().any(|r| rects_overlap(rect, r))
}

/// Choose a top-left bubble position near `anchor` that stays inside `work_area`
/// and avoids every rectangle in `avoid_rects` (focus field, target button, etc.).
pub fn place_bubble(
    anchor: (i32, i32),
    bubble_size: (i32, i32),
    avoid_rects: &[Rect],
    work_area: Rect,
) -> (i32, i32) {
    let (bw, bh) = (bubble_size.0.max(0), bubble_size.1.max(0));
    let candidates = [
        // Above-right of anchor (default floating chat position).
        (anchor.0 + BUBBLE_GAP_PX, anchor.1 - bh - BUBBLE_GAP_PX),
        // Below-right of anchor.
        (anchor.0 + BUBBLE_GAP_PX, anchor.1 + BUBBLE_GAP_PX),
        // Above-left of anchor.
        (anchor.0 - bw - BUBBLE_GAP_PX, anchor.1 - bh - BUBBLE_GAP_PX),
        // Below-left of anchor.
        (anchor.0 - bw - BUBBLE_GAP_PX, anchor.1 + BUBBLE_GAP_PX),
    ];

    for raw in candidates {
        let pos = clamp_to_work_area(raw, (bw, bh), work_area);
        let rect = Rect {
            x: pos.0,
            y: pos.1,
            width: bw as u32,
            height: bh as u32,
        };
        if !overlaps_any(rect, avoid_rects) {
            return pos;
        }
    }

    // Also try directly above or below each avoided rect if anchor candidates collide.
    for avoid in avoid_rects {
        let extra = [
            (avoid.x, avoid.y - bh - BUBBLE_GAP_PX),
            (avoid.x, avoid.y + avoid.height as i32 + BUBBLE_GAP_PX),
            (avoid.x + avoid.width as i32 + BUBBLE_GAP_PX, avoid.y),
            (avoid.x - bw - BUBBLE_GAP_PX, avoid.y),
        ];
        for raw in extra {
            let pos = clamp_to_work_area(raw, (bw, bh), work_area);
            let rect = Rect {
                x: pos.0,
                y: pos.1,
                width: bw as u32,
                height: bh as u32,
            };
            if !overlaps_any(rect, avoid_rects) {
                return pos;
            }
        }
    }

    // Last resort: clamped default candidate.
    clamp_to_work_area(candidates[0], (bw, bh), work_area)
}

/// Auto-fade timer for informational bubbles that pauses while hovered.
#[derive(Clone, Debug)]
pub struct BubbleFadeTimer {
    remaining: Duration,
    last_tick: Option<Instant>,
    pub hovered: bool,
}

impl BubbleFadeTimer {
    pub fn new(duration: Duration) -> Self {
        Self {
            remaining: duration,
            last_tick: None,
            hovered: false,
        }
    }

    pub fn set_hovered(&mut self, hovered: bool, now: Instant) {
        self.tick(now);
        self.hovered = hovered;
    }

    /// Advance the timer; returns `true` when the bubble should fade out.
    pub fn tick(&mut self, now: Instant) -> bool {
        let prev = self.last_tick.replace(now);
        if self.hovered {
            return false;
        }
        if let Some(last) = prev {
            let elapsed = now.saturating_duration_since(last);
            self.remaining = self.remaining.saturating_sub(elapsed);
        }
        self.remaining.is_zero()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_enforces_five_word_cap() {
        let long = clamp_bubble_words("Opening Google Chrome browser window right now please wait");
        assert!(long.split_whitespace().count() <= 5, "got: {long:?}");
        assert_eq!(clamp_bubble_words("Done ✓"), "Done ✓");
        assert_eq!(clamp_bubble_words("Which file?"), "Which file?");

        let b = Bubble::info(
            BubbleSide::AriesLeft,
            "Clicking the blue save button in the corner now",
        );
        assert_eq!(b.text.split_whitespace().count(), 5);
    }

    #[test]
    fn place_bubble_avoids_focus_and_buttons() {
        let work_area = Rect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        let avoid = [
            // Covers above-right of anchor (200, 200).
            Rect {
                x: 200,
                y: 120,
                width: 220,
                height: 80,
            },
            // Covers below-right of anchor.
            Rect {
                x: 200,
                y: 205,
                width: 220,
                height: 80,
            },
        ];
        let size = (160, 44);
        let pos = place_bubble((200, 200), size, &avoid, work_area);
        let placed = Rect {
            x: pos.0,
            y: pos.1,
            width: size.0 as u32,
            height: size.1 as u32,
        };
        assert!(pos.0 >= work_area.x && pos.1 >= work_area.y);
        assert!(pos.0 + size.0 <= work_area.width as i32);
        assert!(pos.1 + size.1 <= work_area.height as i32);
        for r in &avoid {
            assert!(
                !rects_overlap(placed, *r),
                "bubble {placed:?} overlapped {r:?}"
            );
        }
    }

    #[test]
    fn fade_timer_pauses_on_hover() {
        let t0 = Instant::now();
        let mut timer = BubbleFadeTimer::new(Duration::from_millis(100));
        assert!(!timer.tick(t0));
        timer.set_hovered(true, t0 + Duration::from_millis(50));
        assert!(!timer.tick(t0 + Duration::from_millis(500)));
        timer.set_hovered(false, t0 + Duration::from_millis(500));
        assert!(!timer.tick(t0 + Duration::from_millis(530)));
        assert!(timer.tick(t0 + Duration::from_millis(560)));
    }
}
