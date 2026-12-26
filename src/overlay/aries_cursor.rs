//! Native renderer for the Aries overlay cursor using the UNCHANGED SVG assets
//! in `assets/ui/cursor/{aries_cursor,aries_cursor_glow,aries_cursor_click}.svg`.
//! Parses each SVG once via `resvg::usvg` and renders onto a premultiplied `tiny-skia`
//! pixmap aligned to the tilted apex hotspot `(22.75, 15.43)` in 64×64 space.

use std::sync::OnceLock;

use resvg::{tiny_skia, usvg};
use tiny_skia::{Pixmap, Transform};

use super::hud_snapshot::AriesCursorSnapshot;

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

/// Render the exact unchanged SVG cursor asset at `scale_factor` (1.0 = 44 px, 1.5 = 66 px).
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
}
