#!/usr/bin/env python3
"""Draw the JSON Arbor app icon and emit PNG + macOS .icns."""

import math
import subprocess
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
SIZE = 1024
# Slightly larger than the neighboring light tiles to balance the dark fill.
TILE_INSET = 78
TILE_CORNER = 248


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))


def background():
    img = Image.new("RGB", (SIZE, SIZE))
    px = img.load()
    for y in range(SIZE):
        height = max(0, min(1, (y - TILE_INSET) / (SIZE - 2 * TILE_INSET)))
        row = lerp((35, 71, 76), (13, 28, 35), height)
        for x in range(SIZE):
            light = max(0, 1 - math.hypot(x - 420, (y - 160) * 1.2) / 675)
            px[x, y] = lerp(row, (76, 124, 120), 0.35 * light**2)
    return img


def tile_mask(inset, corner):
    # Superelliptic corner arcs meet the four straight edges smoothly.
    scale = 3
    mask = Image.new("L", (SIZE * scale, SIZE * scale))
    center = SIZE / 2
    reach = center - inset - corner
    points = []
    for quadrant, (sign_x, sign_y) in enumerate(((1, 1), (-1, 1), (-1, -1), (1, -1))):
        for step in range(65):
            angle = math.pi / 2 * (quadrant + step / 64)
            offset_x = sign_x * (reach + corner * abs(math.cos(angle)) ** 0.6)
            offset_y = sign_y * (reach + corner * abs(math.sin(angle)) ** 0.6)
            points.append(((center + offset_x) * scale, (center + offset_y) * scale))
    ImageDraw.Draw(mask).polygon(points, fill=255)
    return mask.resize((SIZE, SIZE), Image.Resampling.LANCZOS)


def vertical_gradient(top, bottom, bounds):
    start, end = bounds
    gradient = Image.new("RGB", (1, SIZE))
    gradient.putdata([
        lerp(top, bottom, max(0, min(1, (y - start) / (end - start))))
        for y in range(SIZE)
    ])
    return gradient.resize((SIZE, SIZE))


def disk(draw, xy, radius, color):
    x, y = xy
    draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill=color)


def capsule(draw, a, b, width, color):
    draw.line([a, b], fill=color, width=width)
    disk(draw, a, width / 2, color)
    disk(draw, b, width / 2, color)


def tree_mask():
    mask = Image.new("L", (SIZE, SIZE))
    draw = ImageDraw.Draw(mask)
    stroke = 86
    trunk_x = 358
    root = (trunk_x, 280)
    branches = ((672, 502), (672, 724))
    capsule(draw, root, (trunk_x, branches[-1][1]), stroke, 255)
    disk(draw, root, 86, 255)
    for tip in branches:
        capsule(draw, (trunk_x, tip[1]), tip, stroke, 255)
        disk(draw, tip, 76, 255)
    return mask


def shadow(mask, offset, radius, opacity):
    shifted = Image.new("L", mask.size)
    shifted.paste(mask, (0, offset))
    layer = Image.new("RGBA", mask.size, (0, 0, 0, 0))
    blurred = shifted.filter(ImageFilter.GaussianBlur(radius))
    layer.putalpha(blurred.point(lambda alpha: round(alpha * opacity)))
    return layer


def draw_icon():
    tile = tile_mask(TILE_INSET, TILE_CORNER)
    inner_tile = tile_mask(TILE_INSET + 4, TILE_CORNER - 4)
    rim = ImageChops.subtract(tile, inner_tile)
    base = Image.composite(
        vertical_gradient((101, 152, 149), (34, 56, 65), (TILE_INSET, SIZE - TILE_INSET)),
        background(),
        rim,
    ).convert("RGBA")
    glyph = tree_mask()
    base.alpha_composite(shadow(glyph, 12, 14, 0.32))
    mark = vertical_gradient((162, 255, 219), (61, 222, 174), (194, 800)).convert("RGBA")
    mark.putalpha(glyph)
    base.alpha_composite(mark)
    base.putalpha(tile)
    return Image.alpha_composite(shadow(tile, 13, 19, 0.32), base)


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    icon = draw_icon()
    png = ASSETS / "icon.png"
    icon.save(png, "PNG")
    windows_sizes = [(size, size) for size in (16, 24, 32, 48, 64, 128, 256)]
    icon.save(ASSETS / "AppIcon.ico", sizes=windows_sizes, bitmap_format="bmp")

    iconset = ASSETS / "AppIcon.iconset"
    iconset.mkdir(exist_ok=True)
    sizes = {
        "icon_16x16.png": 16,
        "icon_16x16@2x.png": 32,
        "icon_32x32.png": 32,
        "icon_32x32@2x.png": 64,
        "icon_128x128.png": 128,
        "icon_128x128@2x.png": 256,
        "icon_256x256.png": 256,
        "icon_256x256@2x.png": 512,
        "icon_512x512.png": 512,
        "icon_512x512@2x.png": 1024,
    }
    for name, size in sizes.items():
        icon.resize((size, size), Image.Resampling.LANCZOS).save(iconset / name, "PNG")

    icns = ASSETS / "AppIcon.icns"
    subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(icns)], check=True)
    print(png)
    print(icns)


if __name__ == "__main__":
    main()
