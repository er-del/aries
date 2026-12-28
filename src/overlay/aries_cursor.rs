//! Native renderer for the Aries overlay cursor using the UNCHANGED SVG assets
//! in `assets/ui/cursor/{aries_cursor,aries_cursor_glow,aries_cursor_click}.svg`.
//! Parses each SVG once via `resvg::usvg` and renders onto a premultiplied `tiny-skia`
//! pixmap aligned to the tilted apex hotspot `(22.75, 15.43)` in 64×64 space.

use std::{collections::VecDeque, sync::OnceLock, time::Instant};

use resvg::{tiny_skia, usvg};
use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use super::hud_snapshot::{ActionHighlight, AriesCursorSnapshot};

/// Maximum lifetime of a cursor ribbon trail point before fading out (ms).
pub const TRAIL_LIFETIME_MS: u64 = 260;
/// Maximum number of retained cursor ribbon trail points.
pub const MAX_TRAIL_POINTS: usize = 12;
/// Base maximum stroke width of the tapered cursor ribbon trail (logical px).
pub const TRAIL_MAX_WIDTH: f32 = 10.0;

/// One timestamped screen-space point in the tapered ice-blue cursor trail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailPoint {
    pub x: f32,
    pub y: f32,
    pub t: Instant,
}

/// Prune points older than [`TRAIL_LIFETIME_MS`] and cap length to [`MAX_TRAIL_POINTS`].
pub fn tick_trail(trail: &mut VecDeque<TrailPoint>, now: Instant) {
    while let Some(front) = trail.front() {
        if now.saturating_duration_since(front.t).as_millis() > u128::from(TRAIL_LIFETIME_MS) {
            trail.pop_front();
        } else {
            break;
        }
    }
    while trail.len() > MAX_TRAIL_POINTS {
        trail.pop_front();
    }
}

/// Push a new trail point and prune stale entries.
pub fn push_trail_point(trail: &mut VecDeque<TrailPoint>, x: f32, y: f32, now: Instant) {
    if let Some(last) = trail.back()
        && (x - last.x).hypot(y - last.y) < 1.5
    {
        return;
    }
    trail.push_back(TrailPoint { x, y, t: now });
    tick_trail(trail, now);
}

/// Draw the tapered luminous ice-blue ribbon trail (`rgba(185, 219, 255, 0.42)`)
/// with rounded caps, quadratic opacity fade (`frac * frac * 0.65`), and tapered
/// width (`(max_width * frac).max(1.0)`), offset by `(origin_x, origin_y)`.
pub fn composite_motion_trail(
    canvas: &mut Pixmap,
    origin_x: i32,
    origin_y: i32,
    trail: &VecDeque<TrailPoint>,
    scale_factor: f32,
) {
    if trail.len() < 2 {
        return;
    }
    let scale = scale_factor.clamp(0.5, 4.0);
    let max_width = TRAIL_MAX_WIDTH * scale;
    let len = trail.len() as f32;
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    for i in 1..trail.len() {
        let p0 = trail[i - 1];
        let p1 = trail[i];
        let frac = i as f32 / len;
        let alpha = (0.42 * frac * frac * 0.65).clamp(0.0, 1.0);
        if alpha <= 0.002 {
            continue;
        }
        let mut pb = PathBuilder::new();
        pb.move_to(p0.x - origin_x as f32, p0.y - origin_y as f32);
        pb.line_to(p1.x - origin_x as f32, p1.y - origin_y as f32);
        let Some(path) = pb.finish() else {
            continue;
        };
        paint.set_color(Color::from_rgba8(185, 219, 255, (alpha * 255.0).round() as u8));
        let stroke = Stroke {
            width: (max_width * frac).max(1.0),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        canvas.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// Draw the click-through rounded target highlight box around `highlight.rect`
/// in the launch film ice/cobalt palette, offset by `(origin_x, origin_y)`.
pub fn composite_action_highlight(
    canvas: &mut Pixmap,
    origin_x: i32,
    origin_y: i32,
    highlight: ActionHighlight,
    scale_factor: f32,
) {
    let r = highlight.rect;
    if r.width == 0 || r.height == 0 {
        return;
    }
    let scale = scale_factor.clamp(0.5, 4.0);
    let x = (r.x - origin_x) as f32;
    let y = (r.y - origin_y) as f32;
    let w = r.width as f32;
    let h = r.height as f32;
    let rad = (8.0 * scale).min(w / 4.0).min(h / 4.0).max(2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + rad, y);
    pb.line_to(x + w - rad, y);
    pb.quad_to(x + w, y, x + w, y + rad);
    pb.line_to(x + w, y + h - rad);
    pb.quad_to(x + w, y + h, x + w - rad, y + h);
    pb.line_to(x + rad, y + h);
    pb.quad_to(x, y + h, x, y + h - rad);
    pb.line_to(x, y + rad);
    pb.quad_to(x, y, x + rad, y);
    pb.close();
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let (cr, cg, cb, alpha) = if highlight.guide_only {
        (185, 219, 255, 210) // ice blue (#B9DBFF)
    } else {
        (36, 123, 203, 225) // cobalt blue (#247BCB)
    };
    paint.set_color(Color::from_rgba8(cr, cg, cb, alpha));
    let stroke = Stroke {
        width: (2.0 * scale).max(1.5),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    canvas.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

const CURSOR_IDLE_SVG: &[u8] = include_bytes!("../../assets/ui/cursor/aries_cursor.svg");
const CURSOR_GLOW_SVG: &[u8] = include_bytes!("../../assets/ui/cursor/aries_cursor_glow.svg");
const CURSOR_CLICK_SVG: &[u8] = include_bytes!("../../assets/ui/cursor/aries_cursor_click.svg");

/// Logical size of the rendered cursor pixmap before DPI scaling.
pub const CURSOR_LOGICAL_SIZE: f32 = 44.0;
/// Logical hotspot inside the cursor pixmap (tilted apex at `(22.75, 15.43)` in 64×64 space).
pub const CURSOR_HOTSPOT_X: f32 = 15.64;
pub const CURSOR_HOTSPOT_Y: f32 = 10.61;

fn parsed_tree(kind: u8) -> Option<&'static usvg::Tree> {
    static IDLE: OnceLock<Option<usvg::Tree>> = OnceLock::new();
    static GLOW: OnceLock<Option<usvg::Tree>> = OnceLock::new();
    static CLICK: OnceLock<Option<usvg::Tree>> = OnceLock::new();
    let (slot, bytes) = match kind {
        2 => (&CLICK, CURSOR_CLICK_SVG),
        1 => (&GLOW, CURSOR_GLOW_SVG),
        _ => (&IDLE, CURSOR_IDLE_SVG),
    };
    slot.get_or_init(|| usvg::Tree::from_data(bytes, &usvg::Options::default()).ok())
        .as_ref()
}

/// Compute physical top-left screen placement for a cursor snapshot at any DPI scale
/// so the tilted arch apex aligns exactly with `(snap.x, snap.y)` at both 100% and 150%.
pub fn cursor_screen_origin(snap: AriesCursorSnapshot) -> (i32, i32, u32) {
    let scale = snap.scale_factor.clamp(0.5, 4.0);
    let size_px = (CURSOR_LOGICAL_SIZE * scale).round() as u32;
    let x = snap.x - (CURSOR_HOTSPOT_X * scale).round() as i32;
    let y = snap.y - (CURSOR_HOTSPOT_Y * scale).round() as i32;
    (x, y, size_px)
}

/// Logical distance (px) below which the Aries cursor fades near the real pointer.
pub const PROXIMITY_FADE_RADIUS_PX: f32 = 48.0;

/// Compute opacity for the Aries overlay cursor based on distance to the user's
/// real OS pointer. Returns `0.0` while borrowing the real mouse, fades smoothly
/// below `48 px`, and returns `1.0` at `>= 48 px`.
pub fn proximity_alpha(
    aries_pos: (i32, i32),
    real_pos: (i32, i32),
    borrowing_real_mouse: bool,
) -> f32 {
    if borrowing_real_mouse {
        return 0.0;
    }
    let dx = (aries_pos.0 - real_pos.0) as f32;
    let dy = (aries_pos.1 - real_pos.1) as f32;
    let dist = dx.hypot(dy);
    if dist >= PROXIMITY_FADE_RADIUS_PX {
        1.0
    } else if dist <= 8.0 {
        0.25
    } else {
        0.25 + 0.75 * ((dist - 8.0) / (PROXIMITY_FADE_RADIUS_PX - 8.0))
    }
}

/// Draw a small cobalt accent `"A"` badge tag onto the rendered cursor pixmap so
/// Aries's cursor is always visually distinct from the OS pointer.
fn composite_a_tag(pixmap: &mut Pixmap, scale: f32) {
    let w = pixmap.width() as f32;
    let h = pixmap.height() as f32;
    let r = (7.0 * scale).clamp(5.0, w * 0.22);
    let cx = w - r - 1.5 * scale;
    let cy = h - r - 1.5 * scale;

    // Outer white rim for contrast over dark or busy backgrounds.
    let mut ring = PathBuilder::new();
    ring.push_circle(cx, cy, r + 1.0 * scale);
    if let Some(path) = ring.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color(Color::from_rgba8(247, 250, 255, 240));
        pixmap.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Distinct cobalt badge disc (#247BCB).
    let mut disc = PathBuilder::new();
    disc.push_circle(cx, cy, r);
    if let Some(path) = disc.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color(Color::from_rgba8(36, 123, 203, 255));
        pixmap.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Crisp geometric "A" glyph stroked in white.
    let hw = r * 0.44;
    let hh = r * 0.48;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - hw, cy + hh);
    pb.line_to(cx, cy - hh);
    pb.line_to(cx + hw, cy + hh);
    pb.move_to(cx - hw * 0.56, cy + hh * 0.28);
    pb.line_to(cx + hw * 0.56, cy + hh * 0.28);
    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color(Color::from_rgba8(255, 255, 255, 255));
        let stroke = Stroke {
            width: (1.5 * scale).max(1.1),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// Render the exact unchanged SVG cursor asset at `scale_factor` (1.0 = 44 px, 1.5 = 66 px),
/// accented with a distinct cobalt `"A"` badge tag.
pub fn render_aries_cursor(snap: AriesCursorSnapshot) -> Option<Pixmap> {
    let scale = snap.scale_factor.clamp(0.5, 4.0);
    let size_px = (CURSOR_LOGICAL_SIZE * scale).round().max(16.0) as u32;
    let kind = if snap.clicking {
        2
    } else if snap.typing {
        0
    } else {
        1
    };
    let tree = parsed_tree(kind)?;
    let mut pixmap = Pixmap::new(size_px, size_px)?;
    let sx = size_px as f32 / tree.size().width();
    let sy = size_px as f32 / tree.size().height();
    resvg::render(tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());
    composite_a_tag(&mut pixmap, scale);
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
    fn proximity_alpha_fades_near_real_pointer_and_hides_when_borrowing() {
        assert_eq!(proximity_alpha((100, 100), (100, 100), true), 0.0);
        assert_eq!(proximity_alpha((100, 100), (200, 200), true), 0.0);
        assert!(proximity_alpha((100, 100), (120, 100), false) < 1.0);
        assert!(proximity_alpha((100, 100), (100, 100), false) > 0.0);
        assert_eq!(proximity_alpha((100, 100), (148, 100), false), 1.0);
        assert_eq!(proximity_alpha((100, 100), (300, 300), false), 1.0);
    }

    #[test]
    fn cursor_renders_all_three_unchanged_svg_variants() {
        for (clicking, typing) in [(false, true), (false, false), (true, false)] {
            let pm = render_aries_cursor(AriesCursorSnapshot {
                x: 100,
                y: 100,
                clicking,
                typing,
                scale_factor: 1.5,
            })
            .expect("render unchanged SVG cursor");
            assert_eq!(pm.width(), 66);
            assert!(pm.data().iter().any(|&b| b != 0));
        }
    }

    #[test]
    fn trail_prunes_stale_points_caps_length_and_renders() {
        let t0 = Instant::now();
        let mut trail = VecDeque::new();
        for i in 0..20 {
            trail.push_back(TrailPoint {
                x: 10.0 + i as f32 * 6.0,
                y: 20.0 + i as f32 * 3.0,
                t: t0,
            });
        }
        tick_trail(&mut trail, t0 + std::time::Duration::from_millis(100));
        assert_eq!(trail.len(), MAX_TRAIL_POINTS);

        let mut canvas = Pixmap::new(200, 120).unwrap();
        composite_motion_trail(&mut canvas, 0, 0, &trail, 1.0);
        assert!(canvas.data().iter().any(|&b| b != 0));

        tick_trail(&mut trail, t0 + std::time::Duration::from_millis(TRAIL_LIFETIME_MS + 10));
        assert!(trail.is_empty());
    }

    #[test]
    fn action_highlight_renders_rounded_frame() {
        let mut canvas = Pixmap::new(200, 120).unwrap();
        composite_action_highlight(
            &mut canvas,
            0,
            0,
            ActionHighlight {
                rect: crate::desktop::Rect {
                    x: 20,
                    y: 20,
                    width: 100,
                    height: 50,
                },
                guide_only: false,
            },
            1.0,
        );
        assert!(canvas.data().iter().any(|&b| b != 0));
    }
}
