"""Builds the Taser website into site/dist (not committed).

The window on the page wears the app's own compiled stylesheet,
ui/dist/app.css; site.css gives it and the page around it the colours and type
of https://utkukaansck.xyz. Pure Python, no packages:

    python site/build.py
"""

import html
import os
import re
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


def rust_function(match):
    """A function's text from src/, so the page always shows the real code."""
    with open(os.path.join(ROOT, "src", "url_clean.rs"), encoding="utf-8") as f:
        found = re.search(r"^fn %s\(.*?^}$" % match[1], f.read(), re.M | re.S)
    if not found:
        raise SystemExit(f"src/url_clean.rs has no function {match[1]}")
    return html.escape(found[0])


def page():
    """index.html with the real code in its one placeholder."""
    with open(os.path.join(HERE, "index.html"), encoding="utf-8") as f:
        text, count = re.subn(r"<!-- rust: (\w+) -->", rust_function, f.read())
    if count != 1:
        raise SystemExit(f"site/index.html has {count} code placeholders, not 1")
    return text


def main():
    text = page()  # before the old build is removed: this is what can fail
    shutil.rmtree(DIST, ignore_errors=True)
    os.makedirs(DIST, exist_ok=True)
    for name in ("site.css", "site.js"):
        shutil.copyfile(os.path.join(HERE, name), os.path.join(DIST, name))
    shutil.copytree(os.path.join(HERE, "fonts"), os.path.join(DIST, "fonts"))
    with open(os.path.join(DIST, "index.html"), "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    shutil.copyfile(os.path.join(ROOT, "ui", "dist", "app.css"), os.path.join(DIST, "app.css"))
    shutil.copyfile(ICO, os.path.join(DIST, "taser.ico"))
    shutil.copyfile(os.path.join(ROOT, "docs", "media", "social.png"), os.path.join(DIST, "social.png"))
    with open(os.path.join(DIST, "icon.png"), "wb") as f:
        f.write(icon_png())


if __name__ == "__main__":
    main()
