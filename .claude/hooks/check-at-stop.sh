#!/usr/bin/env bash
# Stop hook: when this turn changed files that CI checks, runs those checks
# here and hands any failure back, so it is fixed in the same session
# instead of in a red CI run.
#
#   Rust (.rs, Cargo files, toolchain and lint config): cargo fmt --check,
#     then clippy with and without the selftest feature, warnings as errors.
#   Stylesheet sources (ui/input.css and the files it names with @source):
#     ui/dist/app.css must be what the Tailwind CLI in tools/ builds.
#   Dependencies (Cargo.toml, Cargo.lock, build/make_notices.py and
#     build/licenses/): THIRD-PARTY-NOTICES.txt must be what
#     make_notices.py writes.
#
# Unit tests and the self-test are left to the hand and to CI: they take
# too long for the end of every turn.
#
# "Changed this turn" is measured against the record snapshot.sh made when
# the turn started. Fails open: no record, no git or a missing tool means no
# check, never a held turn.

set -uo pipefail
INPUT=$(cat)
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh" 2>/dev/null || exit 0

cd "${CLAUDE_PROJECT_DIR:-.}" 2>/dev/null || exit 0
TOP=$(git rev-parse --show-toplevel 2>/dev/null) || exit 0
cd "$TOP" || exit 0

SID=$(session_id "$INPUT")
DIR=$(state_dir) || exit 0
SNAP="$DIR/$SID"
# No record means the turn started before this hook was installed.
[ -f "$SNAP" ] || exit 0

# Holding the turn makes Claude carry on and stop again, which runs this
# again: that is what checks the fix. After three holds in a row the turn
# may end, so a failure Claude cannot fix does not loop.
MAX_BLOCKS=3
BLOCKS="$DIR/$SID.blocks"
blocks=0
if printf '%s' "$INPUT" | grep -Eq '"stop_hook_active"[[:space:]]*:[[:space:]]*true'; then
  blocks=$(cat "$BLOCKS" 2>/dev/null || echo 0)
  case "$blocks" in '' | *[!0-9]*) blocks=0 ;; esac
fi

NOW=$(tree_state)
[ "$NOW" = "$(cat "$SNAP")" ] && exit 0
CHANGED=$(changed_paths "$SNAP" "$NOW")
[ -n "$CHANGED" ] || exit 0

touched() { printf '%s\n' "$CHANGED" | grep -Eq "$1"; }

failures=""
notes=""
fail() { failures="${failures}"$'\n\n'"--- $1 ---"$'\n'"$2"; }
note() { notes="${notes:+$notes }$1"; }

# The checks share one budget, kept well inside the hook's 600 s timeout
# (.claude/settings.json): a hook killed mid-check could not put back a file
# a check writes in place.
BUDGET=540

# Runs a check; a failure (not a time-out) goes into the report.
check() { # $1 = name, $2 = seconds allowed, rest = command
  local name=$1 limit=$2 log status left
  shift 2
  left=$((BUDGET - SECONDS))
  if [ "$left" -lt 30 ]; then
    note "$name was not run: the hook's time budget was spent."
    return
  fi
  [ "$limit" -le "$left" ] || limit=$left
  log=$(timeout "$limit" "$@" 2>&1)
  status=$?
  if [ "$status" -eq 124 ]; then
    note "$name did not finish within ${limit}s and was not judged."
  elif [ "$status" -ne 0 ]; then
    fail "$name" "$(printf '%s\n' "$log" | tail -60)"
  fi
}

# ---- Rust ----------------------------------------------------------------
if touched '(\.rs|(^|/)Cargo\.(toml|lock)|^rust-toolchain\.toml|^rustfmt\.toml|(^|/)clippy\.toml|^\.cargo/config\.toml|^deny\.toml)$'; then
  # A missing rustfmt or clippy component is the machine's problem, not the
  # change's: say so instead of holding the turn over it.
  if ! command -v cargo >/dev/null 2>&1; then
    note "Rust files changed but cargo is not on PATH: not checked."
  elif ! cargo fmt --version >/dev/null 2>&1 || ! cargo clippy --version >/dev/null 2>&1; then
    note "Rust files changed but cargo fmt or cargo clippy does not run here: not checked."
  else
    # Plain text: the report goes back to Claude, not to a terminal.
    export CARGO_TERM_COLOR=never
    check "cargo fmt --all --check" 120 cargo fmt --all --check -- --color=never

    # A linked worktree with no target directory would build every
    # dependency from nothing: many gigabytes and minutes. Leave that to
    # the person; the main checkout (and a cloud container) builds.
    target_dir=${CARGO_TARGET_DIR:-target}
    linked_worktree=no
    [ "$(git rev-parse --git-dir)" != "$(git rev-parse --git-common-dir)" ] && linked_worktree=yes
    target=()
    run_clippy=yes
    if [ "$linked_worktree" = yes ] && [ ! -d "$target_dir" ]; then
      run_clippy=no
      note "Clippy was not run: this worktree has no $target_dir/ yet, and a first build fills many GB."
    elif [ "$(uname -s)" = Linux ]; then
      # Taser does not compile for Linux; check it for Windows instead.
      if rustup target list --installed 2>/dev/null | grep -qx x86_64-pc-windows-msvc; then
        target=(--target x86_64-pc-windows-msvc)
      else
        run_clippy=no
        note "Clippy was not run: rustup target add x86_64-pc-windows-msvc first."
      fi
    fi
    if [ "$run_clippy" = yes ]; then
      check "cargo clippy --workspace --all-targets" 270 \
        cargo clippy --workspace --all-targets --locked "${target[@]}" -- -D warnings
      check "cargo clippy --workspace --all-targets --features selftest" 270 \
        cargo clippy --workspace --all-targets --locked --features selftest "${target[@]}" -- -D warnings
    fi
  fi
fi

# ---- ui/dist/app.css -----------------------------------------------------
if touched '^(ui/input\.css|ui/[^/]+\.html|ui/js/.+|installer/ui/.+|ui/dist/app\.css)$'; then
  # tools/ is git-ignored, so a worktree uses the main checkout's copy.
  main_checkout=$(cd "$(git rev-parse --git-common-dir)/.." && pwd)
  tw=""
  for c in tools/tailwindcss.exe tools/tailwindcss "$main_checkout/tools/tailwindcss.exe" "$main_checkout/tools/tailwindcss"; do
    if [ -f "$c" ]; then tw=$c; break; fi
  done
  if [ -z "$tw" ]; then
    note "ui/dist/app.css was not checked: no Tailwind CLI in tools/."
  elif ! "$tw" --help 2>&1 | head -3 | grep -q 'v4\.3\.5'; then
    note "ui/dist/app.css was not checked: $tw is not Tailwind v4.3.5, the version CI builds with."
  else
    built="$DIR/app.css"
    rm -f "$built"
    check "Tailwind build of ui/input.css" 120 "$tw" -i ui/input.css -o "$built" --minify
    if [ -f "$built" ] && ! cmp -s "$built" ui/dist/app.css; then
      fail "ui/dist/app.css is out of date" \
        "It is not what Tailwind builds from ui/input.css. Rebuild it (never edit it by hand):
  $tw -i ui/input.css -o ui/dist/app.css --minify
A new file under ui/js/ also needs its own @source line in ui/input.css."
    fi
    rm -f "$built"
  fi
fi

# ---- THIRD-PARTY-NOTICES.txt ---------------------------------------------
if touched '^(Cargo\.lock|Cargo\.toml|installer/Cargo\.toml|build/make_notices\.py|build/licenses/.+|THIRD-PARTY-NOTICES\.txt)$'; then
  # The first interpreter that really runs: on Windows `python` can be the
  # Store's stand-in, which only prints "Python was not found".
  py=""
  for c in python3 python py; do
    if command -v "$c" >/dev/null 2>&1 && "$c" -c 'import sys; sys.exit(sys.version_info < (3, 8))' >/dev/null 2>&1; then
      py=$c
      break
    fi
  done
  if [ -z "$py" ] || ! command -v cargo >/dev/null 2>&1; then
    note "THIRD-PARTY-NOTICES.txt was not checked: no working Python 3 or no cargo."
  else
    # The script writes the file in place: keep the file as it was and put
    # it back afterwards, so this check leaves the tree unchanged.
    kept="$DIR/notices.txt"
    cp THIRD-PARTY-NOTICES.txt "$kept" 2>/dev/null || kept=""
    if [ -n "$kept" ]; then
      # Also put back if the hook is stopped from outside mid-check.
      trap 'cp "$kept" THIRD-PARTY-NOTICES.txt; rm -f "$kept"' EXIT
      check "python -X utf8 build/make_notices.py" 180 "$py" -X utf8 build/make_notices.py
      if ! cmp -s THIRD-PARTY-NOTICES.txt "$kept"; then
        fail "THIRD-PARTY-NOTICES.txt is out of date" \
          "It is not what build/make_notices.py writes from Cargo.lock. Regenerate it (never edit it by hand):
  python -X utf8 build/make_notices.py"
      fi
      cp "$kept" THIRD-PARTY-NOTICES.txt
      rm -f "$kept"
      trap - EXIT
    fi
  fi
fi

# ---- Report --------------------------------------------------------------
json_string() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g' | tr -d '\n\r'; }

if [ -n "$failures" ]; then
  if [ "$blocks" -ge "$MAX_BLOCKS" ]; then
    rm -f "$BLOCKS"
    printf '{"systemMessage": "%s"}\n' \
      "$(json_string "The turn ended with CI checks still failing (held $MAX_BLOCKS times already): see the last hold for which. $notes")"
    exit 0
  fi
  echo $((blocks + 1)) >"$BLOCKS"
  {
    printf 'The files changed this turn fail checks that CI runs. Fix these before finishing:%s\n' "$failures"
    [ -z "$notes" ] || printf '\nAlso: %s\n' "$notes"
  } >&2
  exit 2
fi

rm -f "$BLOCKS"
[ -z "$notes" ] || printf '{"systemMessage": "%s"}\n' "$(json_string "$notes")"
exit 0
