"""Build assets/icon.ico from assets/icon.png.

Run: uv run --with pillow python scripts/gen_icon.py

The source PNG is a wide canvas with a dark rounded-square badge and a small
white mark inside it (the mark takes only ~69% of the badge width and ~50% of
its height). At tray sizes that reads as a tiny dot on a dark taskbar, so the
mark is lifted off the source and placed on a clean badge where it fills the
canvas: the tile is drawn edge to edge and the mark takes 84% of the width.
One multi-size .ico is written for the exe resource and the tray icon.
"""

from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
CANVAS = 1024
# Share of the canvas width the white mark spans; leaves ~8% padding each side.
MARK_WIDTH = 0.84
# Tile corner radius as a share of the side, matching the original badge.
RADIUS = 0.24
TILE = (7, 7, 9, 255)


def extract_mark(src: Image.Image) -> Image.Image:
    """The white mark from the badge as a white image with an alpha mask."""
    rgba = src.convert("RGBA")
    # Only the opaque part of the source can hold the mark.
    alpha_box = rgba.getchannel("A").getbbox()
    tile = rgba.crop(alpha_box)

    # The badge is near-black and the mark is white, so brightness is the mask.
    gray = tile.convert("L")
    mask = gray.point(lambda v: max(0, min(255, round((v - 24) * 255 / (255 - 24)))))
    # Ignore the faint anti-aliased outer edge of the badge itself.
    mask_box = mask.point(lambda v: 255 if v > 90 else 0).getbbox()
    if not mask_box:
        raise SystemExit("no mark found in assets/icon.png")
    mask = mask.crop(mask_box)
    mark = Image.new("RGBA", mask.size, (255, 255, 255, 255))
    mark.putalpha(mask)
    return mark


def main() -> None:
    src = Image.open(ROOT / "assets" / "icon.png")
    mark = extract_mark(src)

    tile = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    draw = ImageDraw.Draw(tile)
    draw.rounded_rectangle((0, 0, CANVAS - 1, CANVAS - 1), radius=int(CANVAS * RADIUS), fill=TILE)

    width = round(CANVAS * MARK_WIDTH)
    height = round(width * mark.height / mark.width)
    scaled = mark.resize((width, height), Image.LANCZOS)
    # Centred, nudged up a hair the way the source lockup is.
    x = (CANVAS - width) // 2
    y = (CANVAS - height) // 2 - round(CANVAS * 0.01)
    tile.alpha_composite(scaled, (x, y))

    big = tile.resize((256, 256), Image.LANCZOS)
    big.save(ROOT / "assets" / "icon.ico", format="ICO", sizes=[(s, s) for s in SIZES])
    print("wrote assets/icon.ico with sizes:", ", ".join(str(s) for s in SIZES))
    print(f"mark {width}x{height} of {CANVAS} canvas")


if __name__ == "__main__":
    main()
