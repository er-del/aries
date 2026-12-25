"""Generate assets/aries.ico (16..256 px) matching assets/aries.svg geometry."""
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "aries.ico"
SIZES = [16, 24, 32, 48, 64, 128, 256]


def cubic_bezier(p0, p1, p2, p3, steps=48):
    pts = []
    for i in range(steps + 1):
        t = i / steps
        mt = 1.0 - t
        x = (
            mt**3 * p0[0]
            + 3 * mt**2 * t * p1[0]
            + 3 * mt * t**2 * p2[0]
            + t**3 * p3[0]
        )
        y = (
            mt**3 * p0[1]
            + 3 * mt**2 * t * p1[1]
            + 3 * mt * t**2 * p2[1]
            + t**3 * p3[1]
        )
        pts.append((x, y))
    return pts


def draw_round_polyline(draw, pts, width, fill):
    if len(pts) > 1:
        draw.line(pts, fill=fill, width=width, joint="curve")
    r = width / 2.0
    for x, y in (pts[0], pts[-1]):
        draw.ellipse((x - r, y - r, x + r, y + r), fill=fill)


def render(size: int) -> Image.Image:
    ss = 4
    w = size * ss
    scale = w / 64.0
    img = Image.new("RGBA", (w, w), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    # Rounded square background (#0F6CBD)
    pad = 2 * scale
    draw.rounded_rectangle(
        (pad, pad, w - pad, w - pad),
        radius=14 * scale,
        fill=(0x0F, 0x6C, 0xBD, 255),
    )

    def sc(pt):
        return (pt[0] * scale, pt[1] * scale)

    # Outer arch: M18 44 C18 30 23 21 32 16 C41 21 46 30 46 44
    outer = cubic_bezier(sc((18, 44)), sc((18, 30)), sc((23, 21)), sc((32, 16))) + cubic_bezier(
        sc((32, 16)), sc((41, 21)), sc((46, 30)), sc((46, 44))
    )[1:]
    draw_round_polyline(draw, outer, max(1, round(6 * scale)), (255, 255, 255, 255))

    # Inner arch: M24 44 C24 36 27 31 32 28 C37 31 40 36 40 44
    inner = cubic_bezier(sc((24, 44)), sc((24, 36)), sc((27, 31)), sc((32, 28))) + cubic_bezier(
        sc((32, 28)), sc((37, 31)), sc((40, 36)), sc((40, 44))
    )[1:]
    draw_round_polyline(draw, inner, max(1, round(4 * scale)), (0xCB, 0xE4, 0xFF, 255))

    # Center dot: cx=32 cy=43 r=3.5
    cx, cy, r = 32 * scale, 43 * scale, 3.5 * scale
    draw.ellipse((cx - r, cy - r, cx + r, cy + r), fill=(255, 255, 255, 255))

    return img.resize((size, size), Image.Resampling.LANCZOS)


def main():
    frames = [render(s) for s in SIZES]
    frames[-1].save(
        OUT,
        format="ICO",
        sizes=[(s, s) for s in SIZES],
        append_images=frames[:-1],
    )
    print(f"Wrote {OUT} ({OUT.stat().st_size} bytes) with sizes {SIZES}")


if __name__ == "__main__":
    main()
