//! Screen annotation ink model & renderer adapted from Benson's `InkView.cs`.
//!
//! Supports stroke-by-stroke reveal progress, opposite-brightness soft halo edges
//! (`3.4/0.07`, `2.2/0.11`, `1.1/0.18`) so annotations remain readable on both light
//! and dark backgrounds, smoothstep slide-in transitions (`350 ms`), and instant draw
//! when reduced motion is enabled.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub const INK_SLIDE_SECONDS: f64 = 0.35;
pub const INK_FADE_MS: u64 = 200;

/// Opposite-brightness halo edges `(grow_px, opacity)` drawn underneath ink strokes.
pub const INK_HALO_EDGES: [(f32, f32); 3] = [(3.4, 0.07), (2.2, 0.11), (1.1, 0.18)];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InkPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl InkColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum InkShape {
    Stroke {
        points: Vec<InkPoint>,
        width: f32,
    },
    Wash {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct InkPart {
    pub shape: InkShape,
    pub color: InkColor,
    pub on_dark: bool,
    pub start_sec: f64,
    pub duration_sec: f64,
}

impl InkPart {
    /// Progress in `0.0..=1.0` at `elapsed_sec`.
    pub fn progress(&self, elapsed_sec: f64, reduce_motion: bool) -> f32 {
        if reduce_motion || self.duration_sec <= 0.0 {
            return 1.0;
        }
        ((elapsed_sec - self.start_sec) / self.duration_sec).clamp(0.0, 1.0) as f32
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InkPage {
    pub parts: Vec<InkPart>,
    pub came_from: InkPoint,
}

impl InkPage {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn total_seconds(&self) -> f64 {
        self.parts
            .iter()
            .map(|p| p.start_sec + p.duration_sec.max(0.0))
            .fold(0.0, f64::max)
            .max(if self.came_from.x != 0.0 || self.came_from.y != 0.0 {
                INK_SLIDE_SECONDS
            } else {
                0.0
            })
    }

    /// Remaining slide offset at `elapsed_sec` using smoothstep easing.
    pub fn slide_offset(&self, elapsed_sec: f64, reduce_motion: bool) -> InkPoint {
        if reduce_motion {
            return InkPoint::default();
        }
        let slid = (elapsed_sec / INK_SLIDE_SECONDS).clamp(0.0, 1.0);
        let left = (1.0 - slid * slid * (3.0 - 2.0 * slid)) as f32;
        InkPoint {
            x: self.came_from.x * left,
            y: self.came_from.y * left,
        }
    }

    pub fn is_complete(&self, elapsed_sec: f64, reduce_motion: bool) -> bool {
        reduce_motion || elapsed_sec >= self.total_seconds()
    }
}

/// Render an `InkPage` at `elapsed_sec` into premultiplied RGBA bytes (`width × height`).
/// Every halo edge is rendered beneath all ink fills so intersecting strokes never fade.
pub fn render_ink_page_rgba(
    width: u32,
    height: u32,
    page: &InkPage,
    elapsed_sec: f64,
    reduce_motion: bool,
) -> Vec<u8> {
    let w = width.max(1);
    let h = height.max(1);
    let Some(mut pixmap) = Pixmap::new(w, h) else {
        return vec![0; (w * h * 4) as usize];
    };
    let offset = page.slide_offset(elapsed_sec, reduce_motion);
    let tf = Transform::from_translate(offset.x, offset.y);
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };

    // Pass 1: halo edges beneath all ink.
    for part in &page.parts {
        let progress = part.progress(elapsed_sec, reduce_motion);
        if progress <= 0.0 {
            continue;
        }
        if let InkShape::Stroke { points, width: sw } = &part.shape
            && let Some(path) = partial_polyline(points, progress)
        {
            let strength = if part.on_dark { 1.0 } else { 2.2 };
            let (er, eg, eb) = if part.on_dark {
                (0, 0, 0)
            } else {
                (255, 255, 255)
            };
            for (grow, share) in INK_HALO_EDGES {
                let alpha = (share * strength).clamp(0.0, 1.0);
                paint.set_color(Color::from_rgba8(er, eg, eb, (alpha * 255.0).round() as u8));
                let stroke = Stroke {
                    width: sw + grow * 2.0,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, tf, None);
            }
        }
    }

    // Pass 2: main ink strokes and translucent washes.
    for part in &page.parts {
        let progress = part.progress(elapsed_sec, reduce_motion);
        if progress <= 0.0 {
            continue;
        }
        match &part.shape {
            InkShape::Stroke { points, width: sw } => {
                if let Some(path) = partial_polyline(points, progress) {
                    paint.set_color(Color::from_rgba8(
                        part.color.r,
                        part.color.g,
                        part.color.b,
                        255,
                    ));
                    let stroke = Stroke {
                        width: *sw,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    };
                    pixmap.stroke_path(&path, &paint, &stroke, tf, None);
                }
            }
            InkShape::Wash {
                x,
                y,
                width: rw,
                height: rh,
            } => {
                let reveal_w = (rw * progress).max(0.0);
                if reveal_w > 0.5 && *rh > 0.5 {
                    let mut pb = PathBuilder::new();
                    if let Some(rect) = tiny_skia::Rect::from_xywh(*x, *y, reveal_w, *rh) {
                        pb.push_rect(rect);
                        if let Some(path) = pb.finish() {
                            let alpha: f32 = if part.on_dark { 0.34 } else { 0.45 };
                            paint.set_color(Color::from_rgba8(
                                part.color.r,
                                part.color.g,
                                part.color.b,
                                (alpha * 255.0).round() as u8,
                            ));
                            pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tf, None);
                        }
                    }
                }
            }
        }
    }

    pixmap.take()
}

fn partial_polyline(points: &[InkPoint], progress: f32) -> Option<tiny_skia::Path> {
    if points.len() < 2 || progress <= 0.0 {
        return None;
    }
    let total_len: f32 = points
        .windows(2)
        .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
        .sum();
    if total_len <= 0.0 {
        return None;
    }
    let target = total_len * progress.clamp(0.0, 1.0);
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].x, points[0].y);
    let mut acc = 0.0;
    for w in points.windows(2) {
        let seg = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
        if acc + seg <= target {
            pb.line_to(w[1].x, w[1].y);
            acc += seg;
        } else if seg > 0.0 {
            let frac = (target - acc) / seg;
            pb.line_to(
                w[0].x + (w[1].x - w[0].x) * frac,
                w[0].y + (w[1].y - w[0].y) * frac,
            );
            break;
        }
    }
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_progress_slide_and_halo_render() {
        let page = InkPage {
            parts: vec![
                InkPart {
                    shape: InkShape::Stroke {
                        points: vec![InkPoint { x: 4.0, y: 12.0 }, InkPoint { x: 60.0, y: 12.0 }],
                        width: 3.0,
                    },
                    color: InkColor::rgb(0x24, 0x7B, 0xCB),
                    on_dark: true,
                    start_sec: 0.0,
                    duration_sec: 0.4,
                },
                InkPart {
                    shape: InkShape::Wash {
                        x: 8.0,
                        y: 20.0,
                        width: 40.0,
                        height: 12.0,
                    },
                    color: InkColor::rgb(0xFF, 0xD1, 0x66),
                    on_dark: false,
                    start_sec: 0.1,
                    duration_sec: 0.3,
                },
            ],
            came_from: InkPoint { x: 20.0, y: 0.0 },
        };
        assert_eq!(page.slide_offset(0.0, false).x, 20.0);
        assert_eq!(page.slide_offset(INK_SLIDE_SECONDS, false).x, 0.0);
        assert_eq!(page.slide_offset(0.0, true).x, 0.0);
        assert!((page.parts[0].progress(0.2, false) - 0.5).abs() < 1e-4);
        assert!(page.is_complete(0.45, false));

        let px = render_ink_page_rgba(72, 40, &page, 0.5, false);
        assert_eq!(px.len(), 72 * 40 * 4);
        assert!(px.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    }
}
