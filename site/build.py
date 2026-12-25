"""Builds the Taser website into site/dist (not committed).

The page wears the app's own compiled stylesheet, ui/dist/app.css, so its
colours, type and controls are the app's. Pure Python, no packages:

    python site/build.py
"""

import os
import shutil
import struct

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
DIST = os.path.join(HERE, "dist")
ICO = os.path.join(ROOT, "assets", "taser.ico")


def icon_png():
    """The 256 px PNG inside the app's icon file."""
    with open(ICO, "rb") as f:
        ico = f.read()
    for i in range(struct.unpack_from("<H", ico, 4)[0]):
        width, *_, size, offset = struct.unpack_from("<BBBBHHII", ico, 6 + 16 * i)
        if width == 0:
            return ico[offset : offset + size]
    raise SystemExit("assets/taser.ico has no 256 px image")


def main():
    shutil.rmtree(DIST, ignore_errors=True)
    os.makedirs(DIST, exist_ok=True)
    for name in ("index.html", "site.css", "site.js"):
        shutil.copyfile(os.path.join(HERE, name), os.path.join(DIST, name))
    shutil.copyfile(os.path.join(ROOT, "ui", "dist", "app.css"), os.path.join(DIST, "app.css"))
    shutil.copyfile(ICO, os.path.join(DIST, "taser.ico"))
    with open(os.path.join(DIST, "icon.png"), "wb") as f:
        f.write(icon_png())


if __name__ == "__main__":
    main()
