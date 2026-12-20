#!/usr/bin/env bash
# PostToolUse hook (Edit, Write, MultiEdit): formats an edited .rs file with
# rustfmt and the repository's rustfmt.toml, so `cargo fmt --all --check`
# stays clean without being remembered.
#
# rustfmt run on a file does not read Cargo.toml, so the edition is passed
# from the nearest one (2015 otherwise, which rejects 2024 syntax). rustfmt
# also formats the modules the file declares; they are already formatted
# unless someone left them unformatted.
#
# Always exits 0: a syntax error is clippy's to report at the end of the
# turn, and a missing rustfmt must not get in the way of an edit.

set -uo pipefail
INPUT=$(cat)
case "$INPUT" in *'.rs"'*) ;; *) exit 0 ;; esac
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh" 2>/dev/null || exit 0

FILE=$(printf '%s' "$INPUT" | json_field tool_input.file_path)
FILE=${FILE//\\//}
case "$FILE" in *.rs) ;; *) exit 0 ;; esac
[ -f "$FILE" ] || exit 0

# From the file's own directory, so the rustup proxy picks the toolchain of
# the checkout the file is in (a worktree's, say) and its rustfmt.
cd "$(dirname "$FILE")" 2>/dev/null || exit 0
command -v rustfmt >/dev/null 2>&1 || exit 0

edition=2024
d=$PWD
while [ -n "$d" ]; do
  if [ -f "$d/Cargo.toml" ]; then
    e=$(sed -n 's/^edition[[:space:]]*=[[:space:]]*"\([0-9]*\)".*/\1/p' "$d/Cargo.toml" | head -1)
    [ -n "$e" ] && edition=$e
    break
  fi
  [ "$d" = "${d%/*}" ] && break
  d=${d%/*}
done

rustfmt --edition "$edition" "$FILE" >/dev/null 2>&1
exit 0
