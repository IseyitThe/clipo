"""Build assets/icon.ico from assets/icon.png.

Run: uv run --with pillow python scripts/gen_icon.py

The source PNG has wide transparent margins around a rounded-square app icon.
The margins are trimmed so the mark fills the small sizes (16, 20, 24 px) and
one multi-size .ico is written for the executable resource and tray icon.
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SIZES = [(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)]


def main() -> None:
    src = Image.open(ROOT / "assets" / "icon.png").convert("RGBA")
    bbox = src.getchannel("A").getbbox()
    if bbox:
        src = src.crop(bbox)
    side = max(src.size)
    square = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    square.paste(src, ((side - src.width) // 2, (side - src.height) // 2))
    big = square.resize((256, 256), Image.LANCZOS)
    big.save(ROOT / "assets" / "icon.ico", format="ICO", sizes=SIZES)
    print("wrote assets/icon.ico with sizes:", ", ".join(f"{w}" for w, _ in SIZES))


if __name__ == "__main__":
    main()
