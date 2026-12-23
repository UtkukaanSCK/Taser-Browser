"""Builds the Taser website into site/dist (not committed).

One page per language from template.html and the string tables en.json and
tr.json. Pure Python, no packages:

    python site/build.py
"""

import html
import json
import os
import re
import shutil
import struct

HERE = os.path.dirname(os.path.abspath(__file__))
DIST = os.path.join(HERE, "dist")
ICO = os.path.join(HERE, "..", "assets", "taser.ico")
PAGES = {
    "en": {"dir": "", "root": "", "en_url": "./", "tr_url": "tr/", "other": "tr", "other_name": "Türkçe"},
    "tr": {"dir": "tr", "root": "../", "en_url": "../", "tr_url": "./", "other": "en", "other_name": "English"},
}


def read(name):
    with open(os.path.join(HERE, name), encoding="utf-8") as f:
        return f.read()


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
    template = read("template.html")
    tables = {lang: json.loads(read(lang + ".json")) for lang in PAGES}
    if tables["en"].keys() != tables["tr"].keys():
        raise SystemExit(f"keys differ: {sorted(tables['en'].keys() ^ tables['tr'].keys())}")

    for lang, page in PAGES.items():
        values = dict(tables[lang], lang=lang, root=page["root"], en_url=page["en_url"], tr_url=page["tr_url"])
        values.update(other_lang=page["other"], other_url=page[page["other"] + "_url"], other_name=page["other_name"])
        # A key the table lacks stops the build here with a KeyError.
        text = re.sub(r"\{\{(\w+)\}\}", lambda m: html.escape(values[m[1]]), template)
        if "{{" in text:
            raise SystemExit(f"template.html has a placeholder that is not a key: {text[text.index('{{'):][:40]!r}")
        folder = os.path.join(DIST, page["dir"])
        os.makedirs(folder, exist_ok=True)
        with open(os.path.join(folder, "index.html"), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)

    for name in ("site.css", "site.js"):
        shutil.copyfile(os.path.join(HERE, name), os.path.join(DIST, name))
    shutil.copyfile(ICO, os.path.join(DIST, "taser.ico"))
    with open(os.path.join(DIST, "icon.png"), "wb") as f:
        f.write(icon_png())


if __name__ == "__main__":
    main()
