#!/usr/bin/env bash
# UserPromptSubmit hook: records what the working tree looks like as the
# turn starts, so check-at-stop.sh can tell which files the turn changed.
# Fails open: outside a git checkout it does nothing.

set -uo pipefail
INPUT=$(cat)
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh" 2>/dev/null || exit 0

cd "${CLAUDE_PROJECT_DIR:-.}" 2>/dev/null || exit 0
TOP=$(git rev-parse --show-toplevel 2>/dev/null) || exit 0
cd "$TOP" || exit 0

SID=$(session_id "$INPUT")
DIR=$(state_dir) || exit 0
tree_state >"$DIR/$SID" 2>/dev/null
# A new prompt starts a new count of times the Stop check held the turn.
rm -f "$DIR/$SID.blocks"
exit 0
