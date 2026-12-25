//! Native `tiny-skia` renderer for the Aries overlay cursor (`Aries.Layer`).
//! Preserves the exact `assets/aries.svg` silhouette (outer arch, inner arch, center dot)
//! with a soft glow halo and optional click ripple. Never replaces the Windows cursor,
//! always draws on the click-through, `WDA_EXCLUDEFROMCAPTURE` overlay surface.

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

use super::hud_snapshot::AriesCursorSnapshot;

/// Logical size of the rendered cursor pixmap before DPI scaling.
pub const CURSOR_LOGICAL_SIZE: f32 = 44.0;
/// Logical hotspot inside the cursor pixmap (tip of the arch).
pub const CURSOR_HOTSPOT_X: f32 = 22.0;
pub const CURSOR_HOTSPOT_Y: f32 = 11.0;

/// Compute physical top-left screen placement for a cursor snapshot at any DPI scale
/// so the arch tip aligns exactly with `(snap.x, snap.y)` at both 100% and 150%.
pub fn cursor_screen_origin(snap: AriesCursorSnapshot) -> (i32, i32, u32) {
    let scale = snap.scale_factor.clamp(0.5, 4.0);
    let size_px = (CURSOR_LOGICAL_SIZE * scale).round() as u32;
    let x = snap.x - (CURSOR_HOTSPOT_X * scale).round() as i32;
    let y = snap.y - (CURSOR_HOTSPOT_Y * scale).round() as i32;
    (x, y, size_px)
}

/// Render the Aries cursor pixmap at `scale_factor` (1.0 = 44 px, 1.5 = 66 px).
pub fn render_aries_cursor(snap: AriesCursorSnapshot) -> Option<Pixmap> {
    let scale = snap.scale_factor.clamp(0.5, 4.0);
    let size_px = (CURSOR_LOGICAL_SIZE * scale).round().max(16.0) as u32;
    let mut pixmap = Pixmap::new(size_px, size_px)?;
    let s = size_px as f32 / 64.0;
    let xf = Transform::from_scale(s, s);

    // 1. Soft radial glow simulation (concentric translucent circles)
    for (radius, alpha) in [(28.0, 26u8), (22.0, 42u8), (15.0, 60u8)] {
        let mut pb = PathBuilder::new();
        pb.push_circle(32.0, 30.0, radius);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, alpha));
            paint.anti_alias = true;
            pixmap.fill_path(&path, &paint, FillRule::Winding, xf, None);
        }
    }

    // 2. Optional click ripple centered at arch tip (32, 16)
    if snap.clicking {
        let mut fill_pb = PathBuilder::new();
        fill_pb.push_circle(32.0, 16.0, 8.0);
        if let Some(path) = fill_pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, 72));
            paint.anti_alias = true;
            pixmap.fill_path(&path, &paint, FillRule::Winding, xf, None);
        }
        let mut ring_pb = PathBuilder::new();
        ring_pb.push_circle(32.0, 16.0, 14.0);
        if let Some(path) = ring_pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0x4c, 0xc2, 0xff, 150));
            paint.anti_alias = true;
            let stroke = Stroke {
                width: 2.0,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, xf, None);
        }
    }

    // 3. Exact `assets/aries.svg` outer arch: M18 44 C18 30 23 21 32 16 C41 21 46 30 46 44
    let mut outer_pb = PathBuilder::new();
    outer_pb.move_to(18.0, 44.0);
    outer_pb.cubic_to(18.0, 30.0, 23.0, 21.0, 32.0, 16.0);
    outer_pb.cubic_to(41.0, 21.0, 46.0, 30.0, 46.0, 44.0);
    if let Some(outer) = outer_pb.finish() {
        let mut halo = Paint::default();
        halo.set_color(Color::from_rgba8(0x0f, 0x6c, 0xbd, 255));
        halo.anti_alias = true;
        pixmap.stroke_path(
            &outer,
            &halo,
            &Stroke {
                width: 10.5,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            xf,
            None,
        );

        let mut core = Paint::default();
        core.set_color(Color::from_rgba8(0xff, 0xff, 0xff, 255));
        core.anti_alias = true;
        pixmap.stroke_path(
            &outer,
            &core,
            &Stroke {
                width: 6.0,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            xf,
            None,
        );
    }

    // 4. Exact inner arch: M24 44 C24 36 27 31 32 28 C37 31 40 36 40 44
    let mut inner_pb = PathBuilder::new();
    inner_pb.move_to(24.0, 44.0);
    inner_pb.cubic_to(24.0, 36.0, 27.0, 31.0, 32.0, 28.0);
    inner_pb.cubic_to(37.0, 31.0, 40.0, 36.0, 40.0, 44.0);
    if let Some(inner) = inner_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(0xa8, 0xdc, 0xff, 255));
        paint.anti_alias = true;
        pixmap.stroke_path(
            &inner,
            &paint,
            &Stroke {
                width: 4.0,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            xf,
            None,
        );
    }

    // 5. Center dot: cx=32, cy=43, r=3.5
    let mut dot_pb = PathBuilder::new();
    dot_pb.push_circle(32.0, 43.0, 3.5);
    if let Some(dot) = dot_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(0xff, 0xff, 0xff, 255));
        paint.anti_alias = true;
        pixmap.fill_path(&dot, &paint, FillRule::Winding, xf, None);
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
        assert_eq!(x + 22, 500);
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
        assert_eq!(x2 + 33, 500);
        assert_eq!(y2 + 17, 300);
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

