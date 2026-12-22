---
name: xb-selftest
description: How Taser's in-app self-test (src/selftest.rs, --features selftest) is structured and how to add, change or remove steps and checks, including keeping EXPECTED_CHECKS right. Use when a change adds behaviour a script can drive, when a selftest FAILs, or when editing src/selftest.rs.
---

# The in-app self-test

`src/selftest.rs` (~7k lines) drives the real app: UI DOM events → IPC,
shortcuts through `Shortcut::from_key` + `App::handle`, page events, and
captures PNGs. Built only with `--features selftest`; that build uses a fake
Web Store (`webstore::fake`) and `crx::Policy::SelfSigned`, so it is **never
distributed**. Keep test-only code behind `#[cfg(feature = "selftest")]`.

## Structure

- `DELAYS: &[u64]` — one entry per step, the wait *before* that step, with a
  `// N description` comment. For a step with a gate (below) it is only the
  short settle after the event: 300 ms where the gate is the state the step
  reads, 500 to 600 ms where it reads another view or something that must
  not change again, at most 900 ms for a step that checks something stayed
  away (a unit test fails above 900 ms for any gated step). A step without a
  gate keeps a fixed wait only where nothing can be observed; the comment above
  `DELAYS` lists those steps and why (a refusal that leaves no trace, a focus
  move, a time that is the point of the step, a step that only acts).
- `pub fn step(app, n)` asks `gate(n)` (flushing the app first when there is
  one) and then runs
  `run(app, n)`, a big `match n { ... }`. A step usually checks the result of
  the previous step's action, then starts the next action.
- `gate(n)` — what step `n` must see before it runs (a condition on the app,
  or a script's answer in a view): the event its first check reads, such as a
  load, a script's answer, a view drawn, a tab or window state, an install
  settled, a download, a question shown. The clock thread asks again every
  150 ms and runs the step anyway after 25 s (30 s if a script never
  answers), logging `its gate did not open` with the names of the scripts
  still unanswered. A new step gets a gate whenever its first check reads
  state that changes by itself, not a longer `DELAYS` entry: a fixed wait only
  fits one machine's speed, and CI runners are slow and uneven. A gate that
  opens before the state is final makes a flaky step, so make it say what the
  step reads. `answered()` is the gate for a step that would end the view an
  earlier script runs in. Gates are plain `fn` pointers: keep state in
  `remember`/`recall`, not in captures. The first matching arm wins (`gate`'s
  own, then `page_gate`, `overlay_gate`, `policy_gate`, `settings_gate`,
  `extension_gate`), so a number must not appear in two of them.
- Test hosts: example.com, duckduckgo.com and the other real names the steps
  open are mapped to servers of the process (`src/testhosts.rs`), and every
  other name does not resolve, so a step never reaches a live host. A step
  that needs a new name adds it to `SERVED` there (a name not listed fails
  to load, as it would offline); `docs/development.md` "Test hosts" has the
  rules. Do not weaken the mapping to make a step pass.
- The local servers (`serve_*`) serve each connection on its own thread
  (`serve_each`): WebView2 opens spare connections it sends nothing on.
- A session's elevation: `update::page::override_elevated` makes the update
  steps independent of it (a CI runner is elevated).
- `check(name, ok, detail)` logs `PASS name` or `FAIL name -- detail`. Names
  are kebab-case, unique and say the expected behaviour
  (`ext-disabled-lets-the-ad-script-through`).
- Async results (script callbacks) call `check` from the callback; one that
  never returns is caught because the PASS count falls short.
- `SUITES` — the steps cut into runs of consecutive steps that can run alone
  (`XB_SELFTEST_SUITES=overlay`, or `tabs,overlay`; unset runs all). Each
  `Suite { name, first, last, needs_overlay, checks }` is one line (CI reads
  it with `sed`; a unit test keeps the format, the coverage of every step once
  and the sum). A suite starts right after a step that leaves one tab and a
  window of 1200x800 with no overlay open (`policy` after step 211, which
  leaves a second tab that its first step closes), so its first step needs
  nothing from an earlier step; `enter` makes that state when the suite does
  not follow the one before it, and builds the overlay first only for a suite
  with `needs_overlay` (set it when the suite's steps open an overlay page).
  `ENTER`, `SETTLED` and `FINISH` are not steps and run once each (a
  re-send after `ANSWER_MAX` is ignored). A pull request that changes
  `src/selftest.rs` also runs the whole self-test in CI, which is where a
  step that leaves something for a later suite shows. What a step needs that no suite before it may have left: set it
  up in the step, or make the check compare with what was there (step 161
  adds a closed tab if there is none; step 277 compares the launches with the
  count at step 275). `docs/development.md` "Suites" has the list.
- `EXPECTED_CHECKS` — the exact number of PASS lines of a full passing run
  (the sum of the suites' `checks`, kept by a unit test). A mismatch logs an
  `all-expected-checks-ran` FAIL; a run of some suites expects the sum of
  theirs.
- Test extensions live in `test-assets/selftest-ext/`.

## Adding steps

1. Add new steps at the end, in front of the finale (the last step: it closes
   the last tab, quits and ends a full run). Renumbering the middle breaks
   references in commit history and docs, so only the finale takes the next
   number: change `FINAL_STEP`, the arm in `run`, and the `last` of the last
   suite (the last entry of `SUITES`). Add a `DELAYS` entry per step, with comment. A new
   step is in the last suite: it must work from the state that suite's steps
   leave, and start from `enter`'s state when that suite runs alone (the
   last suite's steps leave the two tabs the finale needs). A step of a new
   topic that needs nothing from the steps before it can be a suite of its
   own: one more `Suite` line (the workflow reads the table, so it needs no
   change; set `needs_overlay`) with its first step starting from `enter`'s
   state.
2. Each check: one behaviour, a detail string that says what was seen.
3. Count the new `check(...)` calls that run on a passing path and update
   `EXPECTED_CHECKS` and the `checks` of the suite they are in. Conditional
   checks count only if they always run.
4. Never use real keyboard/mouse input to the desktop or click WebView2's
   native dialogs; things that need a human go to
   `docs/v0.*-manual-checklist.md` instead.
5. Type-check with `cargo clippy --target x86_64-pc-windows-msvc --all-targets --features selftest`
   (see `xb-verify`). The run itself needs Windows (no network); if you could not
   run it, say so. On a pull request the "Self-test" workflow runs every suite
   in its own job; the job of the suite you touched says `all-expected-checks-ran`
   if its `checks` is off, and the `DONE` line has the count it saw.
6. In the commit message name the new steps and the new counts, e.g.
   "New steps 315-318 in settings: … settings 131, EXPECTED_CHECKS 786."
