//! Native `tiny-skia` renderer for the Aries overlay cursor (`assets/ui/cursor/aries_cursor.svg`).
//! Renders the tilted (`-28°`) cyan-to-ice-blue Aries arch with deep-navy outer border,
//! specular highlight, inner glow arch, core dot, soft glow halo, and optional apex click ripple.
//! Never replaces the Windows cursor; draws on the click-through, `WDA_EXCLUDEFROMCAPTURE` surface.

use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, PathBuilder, Pixmap,
    Point, RadialGradient, SpreadMode, Stroke, Transform,
};

use super::hud_snapshot::AriesCursorSnapshot;

/// Logical size of the rendered cursor pixmap before DPI scaling.
pub const CURSOR_LOGICAL_SIZE: f32 = 44.0;
/// Logical hotspot inside the cursor pixmap (tilted apex at `(22.75, 15.43)` in 64×64 space).
pub const CURSOR_HOTSPOT_X: f32 = 15.64;
pub const CURSOR_HOTSPOT_Y: f32 = 10.61;

/// Compute physical top-left screen placement for a cursor snapshot at any DPI scale
/// so the tilted arch apex aligns exactly with `(snap.x, snap.y)` at both 100% and 150%.
pub fn cursor_screen_origin(snap: AriesCursorSnapshot) -> (i32, i32, u32) {
    let scale = snap.scale_factor.clamp(0.5, 4.0);
    let size_px = (CURSOR_LOGICAL_SIZE * scale).round() as u32;
    let x = snap.x - (CURSOR_HOTSPOT_X * scale).round() as i32;
    let y = snap.y - (CURSOR_HOTSPOT_Y * scale).round() as i32;
    (x, y, size_px)
}

/// Render the tilted Aries cursor pixmap at `scale_factor` (1.0 = 44 px, 1.5 = 66 px).
pub fn render_aries_cursor(snap: AriesCursorSnapshot) -> Option<Pixmap> {
    let scale = snap.scale_factor.clamp(0.5, 4.0);
    let size_px = (CURSOR_LOGICAL_SIZE * scale).round().max(16.0) as u32;
    let mut pixmap = Pixmap::new(size_px, size_px)?;
    let s = size_px as f32 / 64.0;
    let base_xf = Transform::from_scale(s, s);

    // 1. Soft radial glow halo behind cursor
    for (radius, alpha) in [(28.0, 26u8), (22.0, 42u8), (15.0, 60u8)] {
        let mut pb = PathBuilder::new();
        pb.push_circle(32.0, 30.0, radius);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, alpha));
            paint.anti_alias = true;
            pixmap.fill_path(&path, &paint, FillRule::Winding, base_xf, None);
        }
    }

    // 2. Optional click ripple centered at tilted apex hotspot (22.75, 15.43)
    if snap.clicking {
        let mut fill_pb = PathBuilder::new();
        fill_pb.push_circle(22.75, 15.43, 7.5);
        if let Some(path) = fill_pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, 72));
            paint.anti_alias = true;
            pixmap.fill_path(&path, &paint, FillRule::Winding, base_xf, None);
        }
        let mut ring_pb = PathBuilder::new();
        ring_pb.push_circle(22.75, 15.43, 13.5);
        if let Some(path) = ring_pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, 153));
            paint.anti_alias = true;
            let stroke = Stroke {
                width: 2.0,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, base_xf, None);
        }
    }

    // Match SVG `translate(-1.5, -1) rotate(-28 32 31)` inside 64×64 space.
    let xf = Transform::from_rotate_at(-28.0, 32.0, 31.0)
        .post_translate(-1.5, -1.0)
        .post_scale(s, s);

    // Build shared paths from `assets/ui/cursor/aries_cursor.svg`
    let mut outer_pb = PathBuilder::new();
    outer_pb.move_to(19.5, 44.5);
    outer_pb.cubic_to(19.5, 30.5, 24.0, 20.5, 32.0, 14.5);
    outer_pb.cubic_to(40.0, 20.5, 44.5, 30.5, 44.5, 44.5);
    let outer = outer_pb.finish();

    let mut highlight_pb = PathBuilder::new();
    highlight_pb.move_to(20.2, 42.0);
    highlight_pb.cubic_to(20.5, 29.8, 24.7, 20.8, 32.0, 15.2);
    highlight_pb.cubic_to(36.8, 18.8, 40.2, 24.2, 42.1, 31.0);
    let highlight = highlight_pb.finish();

    let mut inner_pb = PathBuilder::new();
    inner_pb.move_to(25.0, 44.5);
    inner_pb.cubic_to(25.0, 36.2, 27.6, 31.0, 32.0, 27.6);
    inner_pb.cubic_to(36.4, 31.0, 39.0, 36.2, 39.0, 44.5);
    let inner = inner_pb.finish();

    // 3. Soft drop shadow matching feDropShadow(dx=1, dy=2.5, opacity=0.5)
    let shadow_xf = xf.post_translate(1.0 * s, 2.5 * s);
    if let Some(ref outer_path) = outer {
        let mut shadow = Paint::default();
        shadow.set_color(Color::from_rgba8(0x05, 0x08, 0x0f, 110));
        shadow.anti_alias = true;
        pixmap.stroke_path(
            outer_path,
            &shadow,
            &Stroke {
                width: 6.4,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            shadow_xf,
            None,
        );
    }

    // 4. Outer arch: deep-navy border + cyan-to-ice-blue gradient + specular edge
    if let Some(ref outer_path) = outer {
        let mut navy = Paint::default();
        navy.set_color(Color::from_rgba8(0x00, 0x31, 0x5c, 255));
        navy.anti_alias = true;
        pixmap.stroke_path(
            outer_path,
            &navy,
            &Stroke {
                width: 5.4,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            xf,
            None,
        );

        let mut grad_paint = Paint::default();
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(18.0, 14.0),
            Point::from_xy(46.0, 46.0),
            vec![
                GradientStop::new(0.0, Color::from_rgba8(0xe3, 0xec, 0xff, 255)),
                GradientStop::new(0.35, Color::from_rgba8(0xa3, 0xc9, 0xff, 255)),
                GradientStop::new(0.72, Color::from_rgba8(0x4c, 0xc2, 0xff, 255)),
                GradientStop::new(1.0, Color::from_rgba8(0x0f, 0x6c, 0xbd, 255)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            grad_paint.shader = shader;
        } else {
            grad_paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, 255));
        }
        grad_paint.anti_alias = true;
        pixmap.stroke_path(
            outer_path,
            &grad_paint,
            &Stroke {
                width: 4.1,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            xf,
            None,
        );
    }

    if let Some(ref hi_path) = highlight {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(0xff, 0xff, 0xff, 191));
        paint.anti_alias = true;
        pixmap.stroke_path(
            hi_path,
            &paint,
            &Stroke {
                width: 1.0,
                line_cap: LineCap::Round,
                ..Default::default()
            },
            xf,
            None,
        );
    }

    // 5. Inner arch: deep-navy backing + cyan gradient
    if let Some(ref inner_path) = inner {
        let mut navy = Paint::default();
        navy.set_color(Color::from_rgba8(0x00, 0x31, 0x5c, 255));
        navy.anti_alias = true;
        pixmap.stroke_path(
            inner_path,
            &navy,
            &Stroke {
                width: 3.3,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            xf,
            None,
        );

        let mut grad_paint = Paint::default();
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(24.0, 26.0),
            Point::from_xy(40.0, 45.0),
            vec![
                GradientStop::new(0.0, Color::from_rgba8(0xe3, 0xec, 0xff, 255)),
                GradientStop::new(0.5, Color::from_rgba8(0x4c, 0xc2, 0xff, 255)),
                GradientStop::new(1.0, Color::from_rgba8(0x0f, 0x6c, 0xbd, 255)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            grad_paint.shader = shader;
        } else {
            grad_paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, 255));
        }
        grad_paint.anti_alias = true;
        pixmap.stroke_path(
            inner_path,
            &grad_paint,
            &Stroke {
                width: 2.4,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            xf,
            None,
        );
    }

    // 6. Center luminous core dot with deep-navy rim + specular glint
    let mut rim_pb = PathBuilder::new();
    rim_pb.push_circle(32.0, 43.0, 3.0);
    if let Some(rim) = rim_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(0x00, 0x31, 0x5c, 255));
        paint.anti_alias = true;
        pixmap.fill_path(&rim, &paint, FillRule::Winding, xf, None);
    }

    let mut dot_pb = PathBuilder::new();
    dot_pb.push_circle(32.0, 43.0, 2.4);
    if let Some(dot) = dot_pb.finish() {
        let mut paint = Paint::default();
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(31.52, 42.28),
            0.0,
            Point::from_xy(32.0, 43.0),
            3.12,
            vec![
                GradientStop::new(0.0, Color::from_rgba8(0xff, 0xff, 0xff, 255)),
                GradientStop::new(0.45, Color::from_rgba8(0xa3, 0xc9, 0xff, 255)),
                GradientStop::new(1.0, Color::from_rgba8(0x4c, 0xc2, 0xff, 255)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            paint.shader = shader;
        } else {
            paint.set_color(Color::from_rgba8(0xff, 0xff, 0xff, 255));
        }
        paint.anti_alias = true;
        pixmap.fill_path(&dot, &paint, FillRule::Winding, xf, None);
    }

    let mut glint_pb = PathBuilder::new();
    glint_pb.push_circle(31.3, 42.2, 0.7);
    if let Some(glint) = glint_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(0xff, 0xff, 0xff, 230));
        paint.anti_alias = true;
        pixmap.fill_path(&glint, &paint, FillRule::Winding, xf, None);
    }

    Some(pixmap)
}

/// Composite the Aries cursor onto a full-workspace overlay pixmap without touching
/// the OS cursor. Coordinates are converted relative to `workspace`.
pub fn composite_aries_cursor(
    canvas: &mut Pixmap,
    workspace: crate::desktop::Rect,
    snap: AriesCursorSnapshot,
) {
    let Some(cursor) = render_aries_cursor(snap) else {
        return;
    };
    let (ox, oy, _) = cursor_screen_origin(snap);
    let dx = ox - workspace.x;
    let dy = oy - workspace.y;
    canvas.draw_pixmap(
        dx,
        dy,
        cursor.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_aligns_hotspot_at_100_and_150_dpi() {
        let s100 = AriesCursorSnapshot {
            x: 500,
            y: 300,
            clicking: false,
            typing: false,
            scale_factor: 1.0,
        };
        let (x, y, sz) = cursor_screen_origin(s100);
        assert_eq!(sz, 44);
        assert_eq!(x + 16, 500);
        assert_eq!(y + 11, 300);

        let s150 = AriesCursorSnapshot {
            x: 500,
            y: 300,
            clicking: true,
            typing: false,
            scale_factor: 1.5,
        };
        let (x2, y2, sz2) = cursor_screen_origin(s150);
        assert_eq!(sz2, 66);
        assert_eq!(x2 + 23, 500);
        assert_eq!(y2 + 16, 300);
    }

    #[test]
    fn cursor_renders_non_empty_pixels_for_glide_and_click() {
        for clicking in [false, true] {
            let pm = render_aries_cursor(AriesCursorSnapshot {
                x: 100,
                y: 100,
                clicking,
                typing: false,
                scale_factor: 1.5,
            })
            .expect("render cursor");
            assert_eq!(pm.width(), 66);
            assert!(pm.data().iter().any(|&b| b != 0));
        }
    }
}
