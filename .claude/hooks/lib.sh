# Shared by the hooks in this directory (sourced, not run).
#
# Plain bash and git, so the hooks run in Git Bash on Windows and in a Linux
# cloud container alike. jq is used when it is there, node otherwise.

# One string field of the hook's JSON input (on stdin), by dotted path, e.g.
# `json_field tool_input.file_path`. Prints nothing for a missing or
# non-string field.
json_field() {
  if command -v jq >/dev/null 2>&1; then
    jq -r --arg p "$1" 'getpath($p | split(".")) | strings' 2>/dev/null
  elif command -v node >/dev/null 2>&1; then
    node -e '
      let s = "";
      process.stdin.on("data", (d) => (s += d)).on("end", () => {
        try {
          const v = process.argv[1].split(".").reduce((o, k) => (o == null ? o : o[k]), JSON.parse(s));
          if (typeof v === "string") process.stdout.write(v);
        } catch {}
      });' "$1" 2>/dev/null
  else
    # Last resort: the last occurrence of the key, escapes undone.
    sed -n 's/.*"'"${1##*.}"'"[[:space:]]*:[[:space:]]*"\(\([^"\\]\|\\.\)*\)".*/\1/p' | head -1 |
      sed 's/\\"/"/g; s/\\\//\//g; s/\\\\/\\/g'
  fi
}

# The session id, safe to use in a file name.
session_id() {
  local id
  id=$(printf '%s' "$1" | json_field session_id | tr -cd 'A-Za-z0-9_-')
  printf '%s' "${id:-default}"
}

# Where the hooks keep their per-session records: inside the git directory
# of this checkout (each worktree has its own), so nothing shows in
# `git status`.
state_dir() {
  local d
  d=$(git rev-parse --git-path claude-hooks 2>/dev/null) || return 1
  mkdir -p "$d" 2>/dev/null || return 1
  printf '%s' "$d"
}

# What the working tree looks like: HEAD on the first line, then one
# "path<TAB>blob hash" line for every file that differs from HEAD or is
# untracked and not ignored ("gone" for a deleted one), sorted. Two states
# are equal exactly when the turn between them changed nothing.
tree_state() {
  local paths present
  git rev-parse HEAD 2>/dev/null || echo none
  paths=$(
    {
      git -c core.quotePath=false diff --name-only --no-renames HEAD 2>/dev/null
      git -c core.quotePath=false ls-files --others --exclude-standard 2>/dev/null
    } | LC_ALL=C sort -u
  )
  [ -n "$paths" ] || return 0
  present=$(printf '%s\n' "$paths" | while IFS= read -r p; do [ -f "$p" ] && printf '%s\n' "$p"; done)
  {
    if [ -n "$present" ]; then
      paste <(printf '%s\n' "$present") <(printf '%s\n' "$present" | git hash-object --stdin-paths 2>/dev/null)
    fi
    printf '%s\n' "$paths" | while IFS= read -r p; do [ -f "$p" ] || printf '%s\tgone\n' "$p"; done
  } | LC_ALL=C sort
}

# The paths that differ between two tree states ($1 = a file holding the
# earlier one, $2 = the later one as text): files whose content changed,
# appeared or went back to HEAD, plus whatever commits made in between
# touched.
changed_paths() {
  local before_head now_head
  before_head=$(sed -n 1p "$1")
  now_head=$(printf '%s\n' "$2" | sed -n 1p)
  {
    LC_ALL=C comm -3 <(sed 1d "$1") <(printf '%s\n' "$2" | sed 1d) | sed 's/^\t//' | cut -f1
    if [ "$before_head" != "$now_head" ]; then
      git -c core.quotePath=false diff --name-only --no-renames "$before_head" "$now_head" 2>/dev/null
    fi
  } | sed '/^$/d' | LC_ALL=C sort -u
}
