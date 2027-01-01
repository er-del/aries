//! Aries animated concentric-ring mark adapted from Benson's `BensonMark` / `BensonMarkView`.
//!
//! Renders flat concentric rings spreading from the tip of a white pointer clipped to a disc.
//! Costs zero CPU while `Motion::Still` or when Windows "Animation effects" / reduce-motion is on.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Square design coordinate system (matches Benson's `BensonMark.Side`).
pub const MARK_SIDE: f32 = 26.0;
/// Pointer tip coordinates inside the `26×26` mark square.
pub const MARK_TIP: f32 = 8.6;
/// White pointer outline width in design units.
pub const POINTER_OUTLINE: f32 = 1.5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkPalette {
    /// Resting, listening, thinking, and working.
    #[default]
    Blue,
    /// Waiting for confirmation, or paused.
    Amber,
    /// Error, or active screen recording.
    Red,
    /// Not listening: muted soft blue (never dead gray).
    SoftBlue,
}

impl MarkPalette {
    /// `[disc, outer_ring, middle_ring, inner_ring]` RGBA bytes.
    pub const fn colors_rgba(self) -> [[u8; 4]; 4] {
        match self {
            Self::Amber => [
                [0xD9, 0x74, 0x00, 0xFF],
                [0xF5, 0x8F, 0x0A, 0xFF],
                [0xFF, 0xA6, 0x2B, 0xFF],
                [0xFF, 0xC0, 0x5C, 0xFF],
            ],
            Self::Red => [
                [0x8C, 0x17, 0x10, 0xFF],
                [0xC4, 0x2C, 0x20, 0xFF],
                [0xEE, 0x4D, 0x3E, 0xFF],
                [0xFF, 0x8D, 0x80, 0xFF],
            ],
            Self::SoftBlue => [
                [0x12, 0x3C, 0x80, 0xFF],
                [0x1D, 0x56, 0x9F, 0xFF],
                [0x3B, 0x78, 0xBF, 0xFF],
                [0x74, 0xA3, 0xD8, 0xFF],
            ],
            Self::Blue => [
                [0x05, 0x52, 0xD6, 0xFF],
                [0x0F, 0x74, 0xF5, 0xFF],
                [0x3A, 0x9B, 0xFF, 0xFF],
                [0x7C, 0xC2, 0xFF, 0xFF],
            ],
        }
    }

    pub const fn disc_hex(self) -> &'static str {
        match self {
            Self::Amber => "#D97400",
            Self::Red => "#8C1710",
            Self::SoftBlue => "#123C80",
            Self::Blue => "#0552D6",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkMotion {
    #[default]
    Still,
    /// Rings scale with live voice amplitude (`0.0..=1.0`).
    Voice,
    /// Rings breathe slowly out and in.
    Breathing,
    /// Pointer performs a subtle click tap.
    Tapping,
    /// Rings pulse in opacity gently.
    Pulsing,
}

impl MarkMotion {
    /// Returns whether an animation timer is needed for this motion.
    pub fn needs_timer(self, reduce_motion: bool, current_level: f32, target_level: f32) -> bool {
        if reduce_motion {
            return false;
        }
        match self {
            Self::Still => false,
            Self::Voice => (target_level - current_level).abs() > 0.005,
            Self::Breathing | Self::Tapping | Self::Pulsing => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkRing {
    pub radius: f32,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkFrame {
    pub outer: MarkRing,
    pub middle: MarkRing,
    pub inner: MarkRing,
    pub pointer_shift: f32,
    pub pointer_scale: f32,
}

fn back_and_forth(seconds: f64, one_way: f64) -> f32 {
    ((1.0 - (std::f64::consts::PI * seconds / one_way).cos()) / 2.0) as f32
}

fn ease(t: f64, from: f64, to: f64) -> f32 {
    let x = ((t - from) / (to - from)).clamp(0.0, 1.0);
    (x * x * (3.0 - 2.0 * x)) as f32
}

/// Compute the mark animation frame for `(motion, elapsed_seconds, voice_level)`.
pub fn mark_frame_at(
    motion: MarkMotion,
    seconds: f64,
    level: f32,
    reduce_motion: bool,
) -> MarkFrame {
    let effective = if reduce_motion {
        MarkMotion::Still
    } else {
        motion
    };
    let v = if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let rings = |outer: f32, middle: f32, inner: f32| MarkFrame {
        outer: MarkRing {
            radius: 17.5 * outer,
            opacity: 1.0,
        },
        middle: MarkRing {
            radius: 12.0 * middle,
            opacity: 1.0,
        },
        inner: MarkRing {
            radius: 7.0 * inner,
            opacity: 1.0,
        },
        pointer_shift: 0.0,
        pointer_scale: 1.0,
    };

    match effective {
        MarkMotion::Voice => rings(0.88 + v * 0.22, 0.78 + v * 0.42, 0.65 + v * 0.75),
        MarkMotion::Breathing => {
            let size = |ahead: f64| 0.76 + 0.40 * back_and_forth(seconds + ahead, 1.5);
            rings(size(0.8), size(0.4), size(0.0))
        }
        MarkMotion::Pulsing => {
            let fade = |ahead: f64| 0.35 + 0.65 * back_and_forth(seconds + ahead, 1.3);
            let mut f = rings(1.0, 1.0, 1.0);
            f.outer.opacity = fade(0.6);
            f.middle.opacity = fade(0.3);
            f.inner.opacity = fade(0.0);
            f
        }
        MarkMotion::Tapping => {
            let t = (seconds / 1.7).rem_euclid(1.0);
            let shift = if t < 0.58 {
                1.4 * ease(t, 0.46, 0.58)
            } else if t < 0.68 {
                1.4 - 3.0 * ease(t, 0.58, 0.68)
            } else {
                -1.6 * (1.0 - ease(t, 0.68, 0.80))
            };
            let scale = 1.0
                - 0.07
                    * if t < 0.68 {
                        ease(t, 0.58, 0.68)
                    } else {
                        1.0 - ease(t, 0.68, 0.80)
                    };
            let mut f = rings(1.0, 1.0, 1.0);
            f.pointer_shift = shift;
            f.pointer_scale = scale;
            f
        }
        MarkMotion::Still => rings(1.0, 1.0, 1.0),
    }
}

/// Map Aries's floating `SurfaceState` + `MicState` to a Benson mark palette and motion.
pub fn mark_look_for_state(
    state: crate::ui::SurfaceState,
    mic_listening: bool,
    mic_off: bool,
) -> (MarkPalette, MarkMotion) {
    use crate::ui::SurfaceState;
    match state {
        SurfaceState::Failed => (MarkPalette::Red, MarkMotion::Still),
        SurfaceState::WaitingConfirmation | SurfaceState::Paused | SurfaceState::WaitingForUser => {
            (
                MarkPalette::Amber,
                if matches!(state, SurfaceState::WaitingConfirmation) {
                    MarkMotion::Pulsing
                } else {
                    MarkMotion::Still
                },
            )
        }
        SurfaceState::Planning => (MarkPalette::Blue, MarkMotion::Breathing),
        SurfaceState::Acting => (MarkPalette::Blue, MarkMotion::Tapping),
        SurfaceState::Idle if mic_listening => (MarkPalette::Blue, MarkMotion::Voice),
        SurfaceState::Idle if mic_off => (MarkPalette::SoftBlue, MarkMotion::Still),
        SurfaceState::Typing | SurfaceState::Done | SurfaceState::Stopped | SurfaceState::Idle => {
            (MarkPalette::Blue, MarkMotion::Still)
        }
    }
}

/// Render the circular mark into premultiplied RGBA bytes (`size × size`).
pub fn render_mark_rgba(
    size: u32,
    palette: MarkPalette,
    frame: MarkFrame,
    shows_pointer: bool,
) -> Vec<u8> {
    let px = size.max(1);
    let Some(mut pixmap) = Pixmap::new(px, px) else {
        return vec![0; (px * px * 4) as usize];
    };
    let s = px as f32 / MARK_SIDE;
    let tf = Transform::from_scale(s, s);
    let colors = palette.colors_rgba();
    let c = |idx: usize, op: f32| {
        let [r, g, b, _] = colors[idx];
        Color::from_rgba8(r, g, b, (op.clamp(0.0, 1.0) * 255.0).round() as u8)
    };

    // Clip to outer circle.
    let mut disc_pb = PathBuilder::new();
    disc_pb.push_circle(MARK_SIDE / 2.0, MARK_SIDE / 2.0, MARK_SIDE / 2.0);
    let Some(disc) = disc_pb.finish() else {
        return pixmap.take();
    };
    let Some(mut mask) = tiny_skia::Mask::new(px, px) else {
        return pixmap.take();
    };
    mask.fill_path(&disc, FillRule::Winding, true, tf);

    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color(c(0, 1.0));
    pixmap.fill_path(&disc, &paint, FillRule::Winding, tf, Some(&mask));

    for (idx, ring) in [(1, frame.outer), (2, frame.middle), (3, frame.inner)] {
        if ring.radius <= 0.1 || ring.opacity <= 0.005 {
            continue;
        }
        let mut pb = PathBuilder::new();
        pb.push_circle(MARK_TIP, MARK_TIP, ring.radius);
        if let Some(p) = pb.finish() {
            paint.set_color(c(idx, ring.opacity));
            pixmap.fill_path(&p, &paint, FillRule::Winding, tf, Some(&mask));
        }
    }

    if shows_pointer {
        let mut pb = PathBuilder::new();
        pb.move_to(8.6, 8.6);
        pb.line_to(20.2, 12.776);
        pb.line_to(15.038, 15.038);
        pb.line_to(12.776, 20.2);
        pb.close();
        if let Some(ptr) = pb.finish() {
            let ptr_tf = Transform::from_translate(-MARK_TIP, -MARK_TIP)
                .post_scale(frame.pointer_scale, frame.pointer_scale)
                .post_translate(
                    MARK_TIP + frame.pointer_shift,
                    MARK_TIP + frame.pointer_shift,
                )
                .post_scale(s, s);
            paint.set_color(Color::WHITE);
            pixmap.fill_path(&ptr, &paint, FillRule::Winding, ptr_tf, Some(&mask));
            let stroke = Stroke {
                width: POINTER_OUTLINE,
                line_join: tiny_skia::LineJoin::Round,
                ..Default::default()
            };
            pixmap.stroke_path(&ptr, &paint, &stroke, ptr_tf, Some(&mask));
        }
    }

    pixmap.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_mark_and_reduce_motion_never_need_timer() {
        assert!(!MarkMotion::Still.needs_timer(false, 0.0, 0.0));
        assert!(!MarkMotion::Breathing.needs_timer(true, 0.0, 0.0));
        assert!(!MarkMotion::Voice.needs_timer(false, 0.5, 0.502));
        assert!(MarkMotion::Voice.needs_timer(false, 0.1, 0.7));
        assert!(MarkMotion::Tapping.needs_timer(false, 0.0, 0.0));

        let still = mark_frame_at(MarkMotion::Breathing, 0.8, 0.9, true);
        assert_eq!(still, mark_frame_at(MarkMotion::Still, 0.0, 0.0, false));
    }

    #[test]
    fn voice_motion_scales_rings_and_renders_rgba() {
        let low = mark_frame_at(MarkMotion::Voice, 0.0, 0.0, false);
        let high = mark_frame_at(MarkMotion::Voice, 0.0, 1.0, false);
        assert!(high.outer.radius > low.outer.radius);
        assert!(high.inner.radius > low.inner.radius);

        let bytes = render_mark_rgba(32, MarkPalette::Blue, high, true);
        assert_eq!(bytes.len(), 32 * 32 * 4);
        assert!(bytes.as_chunks::<4>().0.iter().any(|p| p[3] > 200));
    }
}
