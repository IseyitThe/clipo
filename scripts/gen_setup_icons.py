"""Turn the installer and uninstaller artworks into multi-size .ico files."""
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent / "installer" / "assets"
SIZES = [16, 24, 32, 48, 64, 128, 256]

for name in ["installer", "uninstall"]:
    src = Image.open(ROOT / f"{name}.png").convert("RGBA")
    # Trim to visible pixels so the artwork fills the icon instead of keeping
    # a large transparent margin.
    bbox = src.getbbox()
    if bbox:
        src = src.crop(bbox)
    side = max(src.size)
    canvas = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    canvas.paste(src, ((side - src.width) // 2, (side - src.height) // 2))
    canvas = canvas.resize((256, 256), Image.LANCZOS)
    ico = ROOT / f"{name}.ico"
    canvas.save(ico, format="ICO", sizes=[(s, s) for s in SIZES])
    print(f"wrote {ico} ({ico.stat().st_size} bytes)")
