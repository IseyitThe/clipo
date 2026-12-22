"""Build the flag emoji subset: Twemoji Mozilla (CC-BY 4.0 art, Apache-2.0 code).

Run from the repo root:
    uv run --with "fonttools==4.47.2" python scripts/gen_flags.py

Windows' Segoe UI Emoji has no country flags, so clipo bundles a tiny COLR
subset with just the US and Turkish flags used in the language menu. It writes
assets/fonts/twemoji-flags.ttf, which is embedded in the binary and written to
%APPDATA%\\clipo\\fonts at startup for DirectWrite.
"""

import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FONTS = ROOT / "assets" / "fonts"
SOURCE = FONTS / "Twemoji.Mozilla.ttf"
OUT = FONTS / "twemoji-flags.ttf"
URL = "https://github.com/mozilla/twemoji-colr/releases/download/v0.7.0/Twemoji.Mozilla.ttf"

# United States and Turkey; ccmp forms each regional-indicator pair into the flag.
UNICODES = "U+1F1F8,U+1F1F7,U+1F1F9,U+1F1FA"


def main() -> int:
    FONTS.mkdir(parents=True, exist_ok=True)
    if not SOURCE.exists():
        print(f"downloading {URL}")
        urllib.request.urlretrieve(URL, SOURCE)

    subprocess.run(
        [
            sys.executable,
            "-m",
            "fontTools.subset",
            str(SOURCE),
            f"--unicodes={UNICODES}",
            "--layout-features=ccmp",
            "--name-IDs=*",
            "--drop-tables+=DSIG",
            f"--output-file={OUT}",
        ],
        check=True,
    )
    print(f"wrote {OUT.relative_to(ROOT)} ({OUT.stat().st_size / 1024:.1f} KB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
