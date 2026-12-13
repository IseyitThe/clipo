"""Build the UI font: Outfit (SIL Open Font License), regular and semibold.

Run from the repo root:
    uv run --with "fonttools==4.47.2" python scripts/gen_font.py

Google ships Outfit as a variable font. This script instantiates the two
weights clipo uses, trims them to Latin + Turkish, and writes:

    assets/fonts/outfit-regular.ttf
    assets/fonts/outfit-semibold.ttf

The result is embedded in the binary and written to %APPDATA%\\clipo\\fonts at
startup, because DirectWrite cannot open a font from memory.
"""

import subprocess
import sys
import urllib.request
from pathlib import Path

from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parent.parent
FONTS = ROOT / "assets" / "fonts"
SOURCE = FONTS / "Outfit[wght].ttf"
URL = "https://github.com/google/fonts/raw/main/ofl/outfit/Outfit%5Bwght%5D.ttf"

# Basic Latin, Latin-1, Latin Extended-A (covers Turkish) and the punctuation
# the UI actually uses.
UNICODES = ",".join(
    [
        "U+0020-007E",
        "U+00A0-00FF",
        "U+0100-017F",
        "U+2013-2014",
        "U+2018-201D",
        "U+2022",
        "U+2026",
        "U+20BA",
        "U+2190-2193",
    ]
)

WEIGHTS = [
    (400, "outfit-regular.ttf", "Regular"),
    (600, "outfit-semibold.ttf", "SemiBold"),
]


def fetch() -> None:
    FONTS.mkdir(parents=True, exist_ok=True)
    if not SOURCE.exists():
        print(f"downloading {URL}")
        urllib.request.urlretrieve(URL, SOURCE)


def build(weight: int, filename: str, subfamily: str) -> None:
    font = TTFont(SOURCE)
    instantiateVariableFont(font, {"wght": weight}, inplace=True, updateFontNames=True)

    # Both weights must report the same family so DirectWrite treats them as
    # one face with two weights.
    for record in font["name"].names:
        if record.nameID in (1, 16):
            record.string = "Outfit".encode("utf-16-be")
        elif record.nameID in (2, 17):
            record.string = subfamily.encode("utf-16-be")

    staged = FONTS / f"_{filename}"
    font.save(staged)

    out = FONTS / filename
    subprocess.run(
        [
            sys.executable,
            "-m",
            "fontTools.subset",
            str(staged),
            f"--unicodes={UNICODES}",
            "--layout-features=kern,liga",
            "--name-IDs=*",
            "--drop-tables+=DSIG",
            f"--output-file={out}",
        ],
        check=True,
    )
    staged.unlink()
    print(f"wrote {out.relative_to(ROOT)} ({out.stat().st_size / 1024:.0f} KB)")


def main() -> int:
    fetch()
    for weight, filename, subfamily in WEIGHTS:
        build(weight, filename, subfamily)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
