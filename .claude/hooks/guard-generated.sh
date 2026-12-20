#!/usr/bin/env bash
# PreToolUse hook (Edit, Write, MultiEdit): refuses a hand edit of a file
# that a script generates, and says which script to run instead. CI rebuilds
# ui/dist/app.css and THIRD-PARTY-NOTICES.txt and fails on any difference;
# the icon and the media would silently drift from their scripts.
#
# Exit 2 refuses the edit (stderr goes back to Claude); anything else allows.

set -uo pipefail
INPUT=$(cat)
case "$INPUT" in *app.css* | *THIRD-PARTY-NOTICES* | *.ico* | *.svg*) ;; *) exit 0 ;; esac
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh" 2>/dev/null || exit 0

FILE=$(printf '%s' "$INPUT" | json_field tool_input.file_path)
FILE=${FILE//\\//}

case "$FILE" in
  ui/dist/app.css | */ui/dist/app.css)
    how="Tailwind v4.3.5 builds it from ui/input.css and the files that names with @source. Change those, then run:
  ./tools/tailwindcss.exe -i ui/input.css -o ui/dist/app.css --minify" ;;
  THIRD-PARTY-NOTICES.txt | */THIRD-PARTY-NOTICES.txt)
    how="build/make_notices.py writes it from Cargo.lock (licence texts a crate lacks live in build/licenses/). Run:
  python -X utf8 build/make_notices.py" ;;
  assets/*.ico | */assets/*.ico)
    how="assets/make_icon.py draws it. Change the script, then run:
  python assets/make_icon.py" ;;
  docs/media/*.svg | */docs/media/*.svg)
    how="docs/media/make_media.py draws it. Change the script, then run:
  python docs/media/make_media.py" ;;
  *) exit 0 ;;
esac

printf '%s is generated; it is never edited by hand (CLAUDE.md, "Generated files").\n%s\n' "$FILE" "$how" >&2
exit 2
