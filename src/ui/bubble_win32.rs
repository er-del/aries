//! Native layered (`WS_EX_NOACTIVATE`) floating chat bubble and 2-second target
//! ring renderer. Replaces the large 520 px confirm modal for lightweight bubbles
//! and send/upload/attach/share countdown rings.

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::desktop::Rect;
use crate::ui::action_timer::{RING_START_ANGLE_RAD, sweep_angle_rad};
use crate::ui::bubbles::{Bubble, BubbleKind, BubbleSide, place_bubble};

/// Window class name used for the non-activating layered bubble overlay.
pub const BUBBLE_WINDOW_CLASS: &str = "Aries.Bubble";

/// Default logical dimensions for a single floating bubble surface.
pub const DEFAULT_BUBBLE_WIDTH: u32 = 220;
pub const DEFAULT_BUBBLE_HEIGHT: u32 = 44;

/// Render model for the floating bubble overlay layer.
#[derive(Clone, Debug, PartialEq)]
pub struct BubbleOverlayState {
    pub bubble: Bubble,
    pub position: (i32, i32),
    pub progress: Option<f32>,
}

impl BubbleOverlayState {
    pub fn positioned(
        bubble: Bubble,
        anchor: (i32, i32),
        avoid_rects: &[Rect],
        work_area: Rect,
        progress: Option<f32>,
    ) -> Self {
        let position = place_bubble(
            anchor,
            (DEFAULT_BUBBLE_WIDTH as i32, DEFAULT_BUBBLE_HEIGHT as i32),
            avoid_rects,
            work_area,
        );
        Self {
            bubble,
            position,
            progress,
        }
    }
}

/// Build a rounded-rectangle path suitable for `tiny-skia` fills and strokes.
fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Render a pill-shaped WhatsApp-style bubble background (RGBA premultiplied).
/// Text compositing uses the caller's existing font renderer when presenting.
pub fn render_bubble_rgba(bubble: &Bubble, width: u32, height: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(width.max(4), height.max(4))?;
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(match (bubble.side, bubble.kind) {
        (BubbleSide::UserRight, _) => Color::from_rgba8(36, 123, 203, 236),
        (BubbleSide::AriesLeft, BubbleKind::AskYesNo) => Color::from_rgba8(14, 26, 43, 244),
        (BubbleSide::AriesLeft, BubbleKind::WaitCountdown) => Color::from_rgba8(8, 72, 134, 242),
        (BubbleSide::AriesLeft, BubbleKind::Info) => Color::from_rgba8(24, 34, 48, 232),
    });
    let pad = 2.0;
    let rect_path = rounded_rect_path(
        pad,
        pad,
        pixmap.width() as f32 - pad * 2.0,
        pixmap.height() as f32 - pad * 2.0,
        14.0,
    )?;
    pixmap.fill_path(
        &rect_path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );

    let mut border = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    border.set_color(Color::from_rgba8(185, 219, 255, 190));
    let stroke = Stroke {
        width: 1.5,
        ..Stroke::default()
    };
    pixmap.stroke_path(&rect_path, &border, &stroke, Transform::identity(), None);
    Some(pixmap)
}

/// Render the 2-second radial countdown ring starting at 12 o'clock around a
/// target button rectangle (RGBA premultiplied).
pub fn render_wait_ring_rgba(width: u32, height: u32, progress: f32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(width.max(12), height.max(12))?;
    let cx = pixmap.width() as f32 * 0.5;
    let cy = pixmap.height() as f32 * 0.5;
    let radius = cx.min(cy) - 4.0;
    if radius <= 1.0 {
        return Some(pixmap);
    }

    // Subtle full track ring.
    let mut track_pb = PathBuilder::new();
    let steps = 48usize;
    for i in 0..=steps {
        let angle = RING_START_ANGLE_RAD + (i as f32 / steps as f32) * std::f32::consts::TAU;
        let x = cx + radius * angle.cos();
        let y = cy + radius * angle.sin();
        if i == 0 {
            track_pb.move_to(x, y);
        } else {
            track_pb.line_to(x, y);
        }
    }
    if let Some(track) = track_pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(Color::from_rgba8(185, 219, 255, 110));
        let stroke = Stroke {
            width: 3.0,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&track, &paint, &stroke, Transform::identity(), None);
    }

    // Active deep-blue sweep arc.
    let sweep = sweep_angle_rad(progress);
    if sweep > 0.01 {
        let arc_steps = ((sweep / std::f32::consts::TAU) * 48.0).ceil().max(2.0) as usize;
        let mut arc_pb = PathBuilder::new();
        for i in 0..=arc_steps {
            let angle = RING_START_ANGLE_RAD + (i as f32 / arc_steps as f32) * sweep;
            let x = cx + radius * angle.cos();
            let y = cy + radius * angle.sin();
            if i == 0 {
                arc_pb.move_to(x, y);
            } else {
                arc_pb.line_to(x, y);
            }
        }
        if let Some(arc) = arc_pb.finish() {
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            paint.set_color(Color::from_rgba8(36, 123, 203, 245));
            let stroke = Stroke {
                width: 3.5,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&arc, &paint, &stroke, Transform::identity(), None);
        }
    }

    Some(pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_and_wait_ring_render_non_empty_pixels() {
        let bubble = Bubble::wait("Sending to WhatsApp…");
        let pix = render_bubble_rgba(&bubble, DEFAULT_BUBBLE_WIDTH, DEFAULT_BUBBLE_HEIGHT)
            .expect("bubble pixmap");
        assert!(pix.pixels().iter().any(|p| p.alpha() > 0));

        let ring = render_wait_ring_rgba(56, 56, 0.5).expect("ring pixmap");
        assert!(ring.pixels().iter().any(|p| p.alpha() > 0));
    }

    #[test]
    fn overlay_state_uses_smart_placement() {
        let work = Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        };
        let state = BubbleOverlayState::positioned(
            Bubble::info(BubbleSide::AriesLeft, "Done ✓"),
            (1260, 700),
            &[],
            work,
            None,
        );
        assert!(state.position.0 + DEFAULT_BUBBLE_WIDTH as i32 <= 1280);
        assert!(state.position.1 + DEFAULT_BUBBLE_HEIGHT as i32 <= 720);
    }
}
