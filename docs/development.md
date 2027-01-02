# Development

How to build, check, release and measure Taser, and where each file lives.
The tools you need are listed under [Requirements](../README.md#requirements).

## Build and run

The compiled stylesheet `ui/dist/app.css` is checked in, so a plain build needs
no Tailwind. After changing `ui/index.html`, `ui/js/*.js` or `ui/input.css`,
rebuild the CSS first:

```sh
# one-time: download the Tailwind v4 standalone CLI into tools/
curl -L -o tools/tailwindcss.exe https://github.com/tailwindlabs/tailwindcss/releases/download/v4.3.5/tailwindcss-windows-x64.exe

# rebuild the stylesheet (it is embedded into the binary at compile time)
./tools/tailwindcss.exe -i ui/input.css -o ui/dist/app.css --minify
```

```sh
cargo run                 # debug
cargo build --release     # target/release/taser.exe
cargo run --release -- example.com   # optional start URL
```

Setup (`installer/`, package `taser-setup`) carries the `taser.exe` of the
same profile inside it, compressed, so build Taser first (or point
`TASER_EXE` at another one):

```sh
cargo build --release
cargo build --release -p taser-setup   # target/release/taser-setup.exe
```

A release build of Setup with no `taser.exe` to carry warns and builds a
Setup that refuses to install ("This setup file is damaged").

Both exes carry the C runtime inside (`.cargo/config.toml` sets
`+crt-static`), so they do not need the Visual C++ Redistributable's
`VCRUNTIME140.dll`, which a clean Windows lacks. A `RUSTFLAGS` variable
replaces that setting, so a release build with `RUSTFLAGS` set stops with a
message unless it also has `-C target-feature=+crt-static`. Debug builds
and clippy are not checked.

### Building for ARM64

Windows on ARM is `aarch64-pc-windows-msvc`. The target is not in
`rust-toolchain.toml` (every CI job that installs the toolchain would
download its standard library too), so add it once on your PC:

```sh
rustup target add aarch64-pc-windows-msvc
cargo clippy --target aarch64-pc-windows-msvc --workspace --all-targets
```

Type-checking and clippy need nothing else on an x64 PC. To
link, Visual Studio needs the "MSVC ARM64 build tools" component
(`Microsoft.VisualStudio.Component.VC.Tools.ARM64`; in the Visual Studio
Installer, under "Individual components"). Without it, rustc cannot find
the ARM64 linker and falls back to the first `link.exe` on `PATH`, which
may be Git's `link` and fails with "extra operand". Then:

```sh
cargo build --release --target aarch64-pc-windows-msvc
cargo build --release --target aarch64-pc-windows-msvc -p taser-setup
```

The exes are in `target/aarch64-pc-windows-msvc/release/`, and Setup finds
the `taser.exe` next to them, as it does for x64.

`.cargo/config.toml` sets `+crt-static` for this target too, so the same
`RUSTFLAGS` rule as above applies. `cargo deny check` and
`build/make_notices.py` cover the x64 and the ARM64 dependency graphs.

Not verified: that these two exes link, start or pass the self-test on
ARM64. The MSVC ARM64 build tools are not installed on the PC this was
written on, so only the type-check and clippy above were run there. CI
builds and self-tests Taser on a hosted ARM64 runner ("The self-test on
ARM64" below; [design note](v0.5-design.md), "A Windows on ARM build
(#34)"); read its runs for what works.

## Checks

```sh
cargo build
cargo fmt --all --check
cargo deny check        # cargo install cargo-deny --locked
cargo clippy --workspace --all-targets
cargo clippy --workspace --all-targets --features selftest
cargo test --workspace
cargo test --workspace --features selftest   # the self-test's own unit tests
```

`--workspace` takes Setup along. The last line adds the unit tests of the
self-test build (the test hosts' servers, asked by `curl.exe`, and the keys
they keep in the user's key store); CI runs it too. Setup's unit tests write and remove a key of
their own under `HKCU\Software` and a shortcut under `%TEMP%`. GitHub
Actions (`.github/workflows/ci.yml`) runs the same lint and tests on Windows
for every push, fails on unformatted Rust (`rustfmt.toml`) or a file
committed with CRLF line endings (`.gitattributes` keeps LF), and fails on
what `deny.toml` forbids: a crate with a RustSec advisory (vulnerable,
unmaintained or yanked), a licence other than MIT, Apache-2.0 or
Unicode-3.0, or a source other than crates.io. A new advisory fails every
pull request until the crate is updated or the advisory is listed, with a
reason, under `[advisories] ignore`. It also fails when
`THIRD-PARTY-NOTICES.txt` is out of date:
after a dependency change, run `python -X utf8 build/make_notices.py`
(Dependabot's weekly Cargo pull requests need this before they can pass;
a maintainer pushes the regenerated file to the pull request). It also
fails when `ui/dist/app.css` is not what the Tailwind CLI above makes
from `ui/input.css` (the CLI's SHA-256 is pinned in the workflow). It
then builds Taser and Setup in release as `release.yml` does, and keeps
that `taser-setup.exe` for a week as the run's `taser-setup-<commit>`
artifact. A second job, `msrv`, runs
`cargo check --workspace --all-targets --locked` (also with
`--features selftest`) with the `rust-version` in `Cargo.toml`, so code or a
dependency update that needs a newer Rust fails there. A third job,
`macos`, runs `cargo clippy -p taser --all-targets --locked` and
`cargo test -p taser --locked` on `macos-latest`, with `-D warnings`. Taser
compiles there on the stand-ins in `src/native/`, which do nothing yet, and
does not run (`docs/macos-design.md`); Setup and the self-test stay
Windows-only. That job does not block a pull request yet
(`continue-on-error`): its failure shows, but the workflow passes. The
in-app self-test runs in a workflow of its own, `selftest.yml` ("The self-test on a hosted
runner" below).

**Asking Claude on GitHub.** `.github/workflows/claude.yml` runs
[Claude Code Action](https://github.com/anthropics/claude-code-action) when
the repository owner writes "@claude" and a task in a new issue, a comment or
a review. Nobody else can start it, and it skips pull requests from forks. It
runs on Linux, so it can lint for Windows but not run the tests; the
workflows above do that on its pull request. It needs two things once, from
the owner:

1. The [Claude GitHub App](https://github.com/apps/claude) installed on the
   repository.
2. A repository secret named `CLAUDE_CODE_OAUTH_TOKEN`, with the token that
   `claude setup-token` prints. To pay by API use instead, name the secret
   `ANTHROPIC_API_KEY` and give it to `anthropic_api_key` in the workflow.

Every `unsafe` block in `src/native/` has a `// SAFETY:` comment saying
why it is sound, and every `unsafe fn` a `# Safety` section; the module
denies `clippy::undocumented_unsafe_blocks`, `clippy::missing_safety_doc`
and `clippy::unnecessary_safety_comment`, so clippy fails without them (a
private `unsafe fn` keeps its section by hand). The facts most of them rest on (the UI
thread, owned interfaces, out parameters, handlers) are named once at the
top of `src/native/mod.rs`. What runs without a webview has unit tests
there; the WebView2 calls are the in-app self-test's. A file with no unit
tests says so in its module docs: a "Self-test checks:" paragraph names
the checks that cover it, or a "Manual checklist:" one names the section
of a checklist (the system file dialog, which no test may open). The unit
tests in `native::coverage` fail when a file has neither, when a named
check or section no longer exists, or when `mod.rs` stops denying the
lints above.

### The Rust toolchain

`rust-toolchain.toml` names one exact release (`channel`) with
`clippy`, `rustfmt` and the `x86_64-pc-windows-msvc` target. `rustup` uses
it in this folder, and `ci.yml` and `release.yml` install it with `rustup
toolchain install` and stop if `rustc` is not that release, so the release
build does not change when a new stable comes out, and a new Rust's lints
never reach a pull request by surprise. `Cargo.toml` and
`installer/Cargo.toml` have `rust-version` (1.90 today), the oldest release
the code must build with;
the `msrv` job installs exactly that, read from `Cargo.toml` (it fails if
the two files differ) and sets `RUSTUP_TOOLCHAIN` for the job, which wins
over `rust-toolchain.toml`.

To move to a newer Rust, change `channel` in `rust-toolchain.toml` in a
pull request of its own, with whatever clippy or rustc now report fixed
there. Run `rustup toolchain install` and the checks above first. To raise
`rust-version` (a dependency update or the code needs it), change it in both
`Cargo.toml` files and say in the comment above it what needs that release.
`rust-version` stays at or below `channel`. To check the oldest release on
your PC: `cargo +1.90 check --workspace --all-targets --locked` (also with
`--features selftest`).

### Releasing

1. Set the version in `Cargo.toml` and `installer/Cargo.toml`, and add a
   `## [x.y.z] - date` section to `CHANGELOG.md`.
2. Run the checks above and the in-app self-test (below), and go through the
   current `docs/v0.*-manual-checklist.md` on a Windows PC.
3. Tag and push: `git tag vx.y.z && git push origin vx.y.z`.
   `.github/workflows/release.yml` runs `build` once per architecture,
   each natively on a clean runner with read access to the repository
   only: x64 on `windows-latest`, ARM64 on `windows-11-arm`. Each checks
   the tag against `Cargo.toml`, runs the tests, builds Taser and then
   Setup around it, checks from the PE headers that both exes are for its
   architecture, and checks the Setup's size against the update check's
   bounds. The x64 Setup is `taser-setup.exe`, the name every released
   Taser looks for; the ARM64 one is `taser-setup-arm64.exe`
   (`src/update/download.rs` picks by the architecture Taser was built
   for, and a test there checks the workflow uses both names). `verify`
   needs both builds and has no token permission: it checks the files
   arrived as built and writes `SHA256SUMS.txt` with a line for each
   Setup. `release` runs none of the repository's code: it signs one
   provenance attestation per architecture (its Setup and the `taser.exe`
   inside), and makes a **draft** release with both Setups,
   `SHA256SUMS.txt`, `THIRD-PARTY-NOTICES.txt` and that CHANGELOG section.

   **Dry run.** A pull request that changes `release.yml` runs `build`
   and `verify` on itself, and so can a manual run ("Run workflow" on the
   Release workflow's page, or `gh workflow run release.yml --ref
   <branch>`). Without a tag the version check and the release notes are
   skipped, and `release` does not run, so nothing is attested or
   drafted. Both Setups, `SHA256SUMS.txt` and the `taser.exe` of each
   architecture are in the run's `release` artifact for 7 days.
4. Try the draft's `taser-setup.exe` (and `taser-setup-arm64.exe` on an
   ARM PC, if one is at hand), check each with `gh attestation verify
   <file> --repo UtkukaanSCK/Taser-Browser`, then press "Publish
   release".
5. If `site/` changed for this release, run the Website workflow
   (`.github/workflows/site.yml`) on `master`: it puts the page on GitHub
   Pages, and nothing else does.

Never delete the GitHub account or the repository without first shipping a
build that points elsewhere: Taser's update check asks for the repository
by its number (`src/update.rs`), so a deleted repository leaves every
installed Taser with nothing to offer. Renaming either is safe for
Taser's update check and download: they take the owner and repository
names from the check's answer (`Repo` in `src/update.rs`), not from
Taser, so whoever takes a name that was given up cannot serve files to an
installed Taser. Other things still go by the name and must move the same
day: the README's release links and badge, `gh attestation verify --repo`
in the README and above (`--repo` matches by name, so a workflow in a
taken-over name can pass it), the security advisory link in
`.github/ISSUE_TEMPLATE/config.yml`, and "Release page", which opens the
name from the last check until the next one. Before publishing a release,
`cargo test update::tests::real_check -- --ignored` shows that GitHub's
answer still has the form the check accepts.

### Setup's self-test install

A `--features selftest` build of Setup installs under `XB_SELFTEST_DIR`
(`install\Taser`, `profile`, `shortcuts\Desktop`, `shortcuts\Programs`) and
writes its registry keys under `HKCU\Software\TaserSelftest`, so a test
install leaves the real ones alone. It starts nothing and tells Windows
nothing. Like the app's, that build is never distributed.

```sh
TASER_EXE=target/release/taser.exe cargo build -p taser-setup --features selftest --target-dir target/setup-st
export XB_SELFTEST_DIR='C:\tmp\setup-out'   # absolute, or --delete-data keeps the profile
target/setup-st/debug/taser-setup.exe --quiet --engine=google
/c/tmp/setup-out/install/Taser/uninstall.exe --uninstall --quiet --delete-data
```

### In-app self-test

Drives the real app (tabs, navigation, history, blocked schemes, content-IPC
rejection, popups, resize, shortcuts, tab-switch timing) and writes
`selftest.log` plus screenshots to `XB_SELFTEST_DIR` (default: current dir).
Needs no network: the real names its steps open (example.com,
duckduckgo.com and the others) are served by the run itself (see "Test hosts"
below). It runs in an elevated terminal too: an elevated Taser offers no "Update", so the self-test build
answers "not elevated" to the update steps (and step 369 checks that the
page hides "Update" exactly when the real session is not known to be
not elevated).

```sh
XB_SELFTEST_DIR=selftest-out cargo run --release --features selftest
# the last line of selftest.log ends with: DONE failures=0 checks=<n>

# one suite, or a few (see "Suites" below)
XB_SELFTEST_SUITES=overlay XB_SELFTEST_DIR=selftest-out cargo run --release --features selftest
```

The self-test keeps its saved session and window place in
`<XB_SELFTEST_DIR>\profile` (emptied at the start of each run), never in the
real `%LOCALAPPDATA%\Taser`, and its single-instance names follow that
folder, so it runs alongside a normal Taser.

With `XB_SELFTEST_PANIC=1` as well, a self-test build panics on purpose
right after the log starts, before any window: its line must appear in
`<XB_SELFTEST_DIR>\profile\taser.log` (see `docs/v0.4-manual-checklist.md`
"Logs").

Each step has a wait before it (`DELAYS`), and most have a gate as well
(`gate` in `src/selftest.rs`): the event its first check expects, as a
condition on the app (a page loaded and titled, a tab or window state, an
install settled, a download done, a question or an overlay shown) or a
script's answer in a view (the strip drawn, a page's marker, the overlay's
list). The clock thread asks again every 150 ms until it holds, and runs the
step anyway after 25 s (30 s for a script that never answers) so the check
reports what it saw. Before a gated step runs, the app is flushed as the event
loop does after each pass, so the strip it reads is current. The wait of a
gated step is only a short settle after its event: 300 ms where the gate is
the state the step reads, 500 to 600 ms where it reads another view (the
overlay's page, the strip) or something that must not change again, and up to
900 ms where the step checks that something stayed away. A gate that opens too
early is a flaky step, and a longer wait is not the fix: make the gate say what
the step reads (the `INFO ... its gate did not open` line in the log names the
step whose gate never opened, and the scripts still unanswered).

A step keeps a fixed wait where nothing can be observed, and `DELAYS`
says which and why: a refusal that leaves no trace ("nothing should happen":
the wait is the proof), a focus move WebView2 makes by itself, a time that is
the point of the step (a notice's timeout, the answer delay of a question) and
steps that only act. `answered()` is a gate for a step that uses what an
earlier step's script measured, or would end the view such a script runs in (a
crash): every `eval` is listed by name until its answer has come. A unit test
keeps the wait of every gated step at 900 ms or less.

A run passes only with `failures=0`. `n` is the number of PASS lines; if it
differs from what the run expects (a check was skipped, e.g. a script callback
never came back), an `all-expected-checks-ran` FAIL is logged first. A full
run expects `EXPECTED_CHECKS` in `src/selftest.rs`, a run of suites the sum of
theirs. Update them when adding or removing checks.

The self-test build never reaches the Chrome Web Store, nor GitHub (Taser's
own daily check never asks, and its update fails as a network failure at
once): its store and update
service are a fake that answers from a table (`webstore::fake`), and it accepts
packages signed only by their own developer key (`crx::Policy::SelfSigned`),
so it can install and update test extensions. That makes it unsafe as a
browser: **a `--features selftest` build is for testing only and is never
distributed.** A normal build has neither the fake nor that policy.

#### Suites

The steps are one script: most check what the step before did. They are cut
into sixty suites, runs of consecutive steps that each start right after a step
that leaves one tab and a window of 1200x800, with no overlay open, except
`policy`: step 211 leaves a second tab with the print preview up, and
`policy`'s first step (212) closes it; `tab-search`: the full run arrives
from `settings` with a second tab and an overlay page up, and its first step
(377) clears them; `language`: step 399 leaves two tabs and the list up,
and its first step (400) closes them; `downloads`: step 416 leaves two
tabs, and its first step (417) closes the second; and `windows`: its first step (422)
clears the overlay and the extra tabs it finds, as do `newtab`'s (496), after `private-window`'s second tab, and `popups`' (501), after `newtab`'s; `tab-hit` takes the one or two tabs it finds (`popups` leaves two), and `address-bar`'s (518) closes what `tab-hit` leaves; `reader-view`'s (632) closes the tabs `pip-screenshot` leaves, `small-gaps`' (701) the ones `tab-groups` leaves, and `containers`' (719) any it finds; `gesture-pins` takes the two tabs `vertical-tabs` leaves, and `bookmark-folders`' (877), `address-basics`' (901), `tab-actions`' (949), `full-page`'s (980), `passwords`' (994), `back-forward`'s (1004), `clear-range`'s (1015), `smooth-tabs`' (1023), `parallel-download`'s (1027), `browser-import`'s (1029), `newtab-look`'s (1040), `theme`'s (1052), `shortcuts`' (1063), `bookmarks-bar`'s (1076), `toolbar-buttons`' (1092), `wallpapers`' (1111), `customize`'s (1128), `bookmarks-drag`'s (1165), `webrtc`'s (1185), `split-view`'s (1190), `identity`'s (1245), `empty-windows`' (1252), `workspaces`' (1260), `page-menu`'s (1277), `tab-release`'s (1288), `hung-page`'s (1292) and `reading-list`'s (1303) close any they find. `SUITES` in `src/selftest.rs` lists
them, each with the number of PASS lines it makes (`checks`) and whether it
needs the overlay (`needs_overlay`); the full run's `EXPECTED_CHECKS` is the
sum of the `checks`, which a unit test keeps.

| Suite | Steps | Covers | Checks | Last log line at |
| --- | --- | --- | --- | --- |
| `navigation` | 0-20 | the first tab, the "+" button, address bar, back and forward, `pushState`, blocked schemes, content IPC, popups, `target=_blank`, tab cycling, resize, search, stop, closing | 40 | +31 s |
| `tabs` | 21-87 | the strip's facts, CSP, reload, address focus, shortcuts, `window.open`, hostile titles, 30 tabs at three widths, maximize and minimize, popups, renderer crashes, dragging, audio | 190 | +108 s |
| `page-tools` | 88-136 | zoom, F11 and element full screen, the find bar | 90 | +79 s |
| `session` | 137-144 | the saved session and window, the single-instance IPC, restoring tabs, a real second start | 38 | +20 s |
| `overlay` | 145-211 | suggestions, history (its keys, Tab wrap and confirm row), bookmarks, the main menu, downloads, Print, the settings tab opened from the menu | 136 | +89 s |
| `policy` | 212-257 | security indicators, the launch question, certificate errors, crashed pages, Taser's error page | 71 | +80 s |
| `extensions` | 258-318 | the start's reconcile, add, switch, remove, the popup and options, the Web Store, store updates | 104 | +94 s |
| `settings` | 319-376 | the new tab page and home, privacy, site info, pinning, bookmark import, clearing at quit, appearance, Taser's update | 132 | not measured |
| `tab-search` | 377-399 | the address bar offering the open tabs: by address and by title, the switch with ↓ and Enter and with a click, the current and a closed tab left out, tabs on one page once, at most three tab rows, no `user:password@` | 28 | not measured |
| `language` | 400-416 | the language setting: Turkish picked, the strip and the settings page loaded again in it with no English of a sample of keys left, the menu, an error page and the new tab page in Turkish; English back, with an open new tab page following; Same as Windows; a choice beating Windows; the settings tab retitled in each language | 25 | not measured |
| `downloads` | 417-421 | pausing, resuming and cancelling a real, slowly served download: a pause is not running and no failure, a resume runs again without a new start and receives more bytes, a cancel counts as stopped, the strip's downloads button busy only while one runs | 17 | not measured |
| `windows` | 422-448 | Ctrl+N and a second window: its own tab, IPC from it acting on it and a forged tab id refused, fullscreen and Esc in one window, the update dot, the downloads button and the extensions' buttons in both strips, appearance and language in both windows, the session with `others` read back and a saved window opened again, closing a window without quitting, events for a closed window dropped, closing a window that is not the one worked on and one with its menu open; Exit through the menu command asking to quit and saving every window; a tab moved to a new window: its page not loaded again, its pin, its events, no move item for a window's only tab, mute from the tab menu and its Unmute after, a tab of the other window refused from this strip, the new strip listing the tab, fullscreen following the tab; Esc returning the keyboard to the menu button | 59 | not measured |
| `downloads-list` | 449-475 | the downloads page (Ctrl+J, the menu): a slow download paused, resumed and cancelled from its buttons with the row and the page following, a keyboard that stays in its row, Try again in a tab of its own that closes after it, a closed tab's webview parked while its download goes on, and dropped when it ends, five parked at once with the oldest given up and the four kept still cancelled, Clear list, a held file told to the model (stuck, or waiting in the flyout), a program-named download keeping WebView2's flyout, Open and Show in folder asked of the shell (never started), Delete, the same rows in a second window | 39 | not measured |
| `private-window` | 476-495 | Ctrl+Shift+N and a private window: its webview InPrivate in the profile `XbPrivate` with the setting's tracking level and download folder and autofill off, the "Private" mark in its strip only, its caption, the new tab page's note; a cookie set there sent back there and never from a normal window, and gone in a new private window after the last one closed; no history, no session entry, no entry on the closed-tabs stack, and `window.json` the normal window's; a page opened from a private tab a private tab; no tab moves between a private and a normal window either way, and the private tab menu has no move item; no extensions (the profile lists only the browser's own, the button, the page and the popup are refused, no menu row); an address from another program going to a normal window; a private download in the private list and the private strip only, and the list gone with the last private window; a private download's "downloaded" line told to private windows only, and a forged "Clear browsing data", Ctrl+Shift+T and the history and settings pages' clear buttons all absent or refused there; a private tab's icon not kept for the new tab page; then a second tab opens | 48 | not measured |
| `newtab` | 496-500 | the new tab page's site icons, from one tab of its own: a local page with a favicon kept under its site and drawn as an image in its tile (alt text empty, a PNG `data:` source, decoded), the next page, of another site, with no icon getting none (not the one before it) and keeping its letter, the page's layout (a centred column, the wordmark, a 46 px pill search box with its magnifier, round 112 px cells, the sites' heading kept for a screen reader), "Delete all history" emptying the cache and deleting the copies of its file (`.bak`, `.corrupt`) | 8 | not measured |
| `popups` | 501-515 | the windows a page opens, from two local servers (two origins): a window opened with no click refused and `window.open` returning `null`; a click opening a tab with `window.opener` set, `window.open` returning the window, the window's message reaching the opener from that window, and the opener's message reaching it and the tab's start-up hooks having run; the window closing itself (its tab closes and the opener's tab is in front again, not the tab next to it, the opener sees `closed`) and the opener closing it; a `noopener` window with no opener; a click in a frame of another origin (where Google's button is) opening a linked tab whose message reaches the frame and the page; an address with a tracking parameter never requested as written (the page gets `null`, a cleaned unlinked tab opens); a request dropped as if its opener had closed, and one that cannot be held (no room), leaving the page with `null` and no stray tab or an unlinked tab; the same in a private window (a private tab, in the private profile, linked to its opener); before the window's page arrives (an address that never answers), an empty address bar while the opener reaches the blank page there | 28 | not measured |
| `tab-hit` | 516-517 | where a click in the strip lands, by `document.elementFromPoint`: in a restored window the top three rows (y = 0 to 2) are the resize handle, above the tab and above the close button's glyph, and the row below the handle (y = 3) is the close button's; the close button is 24 px with a 14 px glyph; the hit area stops 3 px left of the button and leaves the next tab's first pixel column to that tab; in a maximized window the top row above every tab belongs to that tab, y = 0 above the close glyph and the tab bar's last row under it are the close button's | 9 | not measured |
| `address-bar` | 518-535 | the address bar's completion and the suggestion rows' icons, from one tab of its own with a site seeded in the history and one icon seeded in the cache (`input` events with a chosen `inputType`, no real keys): typed text completed with the rest of its host and only the rest selected, for a site with no icon (a page glyph) and one with it (an image, a PNG `data:` source, decoded, 16 px); the search row last, with a magnifier and the engine's name; Enter opening the completed address and closing the list; no completion after a deletion, for text with a space, or in an IME composition; Esc taking the completion back and keeping the list, then closing it; ↓ onto a search row alone (nothing in the history matching) keeping the typed text, announced as a search, and Enter opening the engine's search; a completion that comes late, for other text or with the caret elsewhere, not applied; Enter opening the box's text, not a row chosen before the box was edited; a site that answers over http only and only with its `www.`, completed from its first letters and opened at its own address | 25 | not measured |
| `settings-tab` | 536-548 | the settings page as a tab (`taser://settings`), from one tab of its own: opened from the menu, with its address, its title and a sidebar and search box that have names, a gear on the tab and the neutral "Taser page" mark (no button to press); the address bar asking for the page at a section switching to the open tab instead of making a second; the search hiding every setting but the ones with the typed text, saying when there are none, and the section coming back when it is cleared; a click on the sidebar moving the tab to a section and the focus to its heading; a change made in the page (the search engine) taking effect; the page refusing to leave itself (to a site, to another page of the browser's own, into a window) and a web page refusing to load it; Ctrl+W closing it and Ctrl+Shift+T bringing it back; the session keeping its address only; a web address typed in the tab turning it into that page; "Clear browsing data" from the tab with no web page open anywhere going through a hidden page and being answered | 20 | not measured |
| `tab-sleep` | 549-573 | sleeping tabs and Ctrl+Tab in order of use, from one tab of its own: the two settings chosen in the settings tab; with the unused time cut to half a second, the unused tab suspended and the active one, the settings tab, a loading tab and one that asked for the location not; a sleeping tab navigated, then woken with its state and running script; "Clear browsing data" answered when the only web page to go through is asleep; "Never" waking what sleeps; Ctrl+Tab walking back through the tabs used while Ctrl is held (a stand-in for the key), Ctrl+Shift+Tab the other way, the release keeping the tab reached; Ctrl+PageDown, and Ctrl+Tab with the setting off, along the strip; an HTTPS-only switch leaving tabs asleep, a GPC one waking them and their sleeping again; a tab of a site allowed to notify kept awake, sleeping once that is taken back, and woken by "Allow" in the site information panel | 20 | not measured |
| `close-zoom-save` | 574-607 | the three new settings with their defaults, changed from the settings page; the default zoom on an open tab, a new one and another site, the strip showing nothing at it, Ctrl+0 going back to it, a changed default leaving a tab's own zoom, 67% set as two thirds, and reaching a sleeping tab; the question before closing a window with several tabs (bringing a window that is not in front forward; Esc and Cancel keeping it, "Don't ask again", no question for one tab) and before quitting with a blank start; the question where to save a download (which keeps its tab awake), answered by the step in place of the system dialog: cancelled, saved with the mark of the web, two one after the other, the first one's tab closed meanwhile | 31 | not measured |
| `pip-screenshot` | 608-631 | picture in picture and screenshots, on local video pages and with a screenshot folder of its own: Ctrl+Shift+Y putting out the playing video rather than the larger paused one, on a page that replaced `requestPictureInPicture`; the menu item taking it back; the message for a video that asks not to be taken, for one in a sandboxed frame and for a page with none, the message line under a strip that stays usable and going after its time; the menu item saving a PNG as wide as the page and saying where, Ctrl+Shift+S adding a second file and leaving the first; the settings tab refused; with the unused time cut to half a second, a background tab kept awake while its video is in the floating window and suspended once it is taken out; a message held back while the full-screen notice is up and shown after it | 15 | not measured |
| `reader-view` | 632-653 | the reader view, from one tab of its own on the test hosts' article page, which hides text, holds scripts, a frame, images and `javascript:`, `data:` and `xb.ui` links, names elements like DOM properties and replaces what its own scripts read the DOM with: Ctrl+Shift+U showing the article in the page's place in a private profile, with its title, byline, blocks, language and focus; only web links being links and nothing live or hidden drawn; the page's other-channel and malformed messages doing nothing; the tab's zoom applying and not the strip's; a Ctrl+click opening a background tab; Back, the menu's row (offered, then leaving) and the reader's own button returning to the page, with the session keeping its address; a link loading in the page, asked for without its tracking parameter from the start; a page without an article saying so; `pushState` closing it; it hiding and returning with its tab and going with it; the menu row greyed on a new tab page | 23 | not measured |
| `signin-sites` | 654-669 | "Open Taser when Windows starts" on keys of the run's own under `HKCU\Software\TaserTest`: off until switched on, the value written and removed, Windows' own `Run` key never naming the build, "turned off in Windows" and a value for another program shown; "Site permissions": the page's own re-read, still on the way, not undoing the section chosen meanwhile; two sites saved on two names of the test hosts, their rows and button names, resetting one leaving the other, "Delete this site's data" asking first, Esc backing out with the data kept, then the cookie and storage gone, and a command for a site no longer listed doing nothing; whether a `Domain=` cookie survived "Delete this site's data" recorded in the log (not judged) | 17 | not measured |
| `tab-groups` | 670-700 | tab groups, from one tab of its own with three more beside it: a group made and another tab added from the tab menu, the chip's text (an unnamed group's colour in words, not cut short), tooltip and accessible name, the group menu's name and colour, Esc putting the keyboard back on the chip; a click collapsing the group that holds the active tab, Ctrl+PageDown passing collapsed tabs, Ctrl+2 expanding the group; a tab the page opens joining and Ctrl+T not; a closed tab reopened into its group; dragging in and out; the group saved to `session.json` and restored; a pinned tab offered no group; "Close group" asking first, Esc keeping it, confirming closing its tabs; collapsing the only group opening a new tab; "Ungroup"; "Close group" on all of the window's tabs keeping the window | 33 | not measured |
| `small-gaps` | 701-718 | from one tab of its own: the reader view's renderer ended with `Page.crash`, the reader closing and the page shown again, not reloaded, and the reader opening again; the same behind another tab, which stays; on `https://example.com./`, the site panel naming the host with its dot, a permission chosen there reaching the page, and "Delete this site's data" deleting what that address stored and not what `https://example.com` did | 11 | not measured |
| `containers` | 719-752 | containers, on a server of the run's own: the menu's list of the starting four, a tab opened in one named on the strip and the address bar, a cookie and `localStorage` value set in one container not seen in another or in the default profile, a pop-up staying in its container, tracking prevention, parameter stripping, Global Privacy Control and HTTPS-only reaching container tabs, a new one taking the download settings, a tab moved to a new window, reopened and restored keeping its container (and its group) and a saved tab of an unknown one not restored, "Clear browsing data" covering a container with a tab open and one with none, the clear at quit covering a used container with no tab, a sleeping tab not cleared through, and the settings' section adding, renaming and deleting one (asked first, its tabs closed, its profile deleted), a delete raising no other window, and a clear asked during a delete or whose window closes still answering | 36 | not measured |
| `recently-closed` | 753-781 | the "Recently closed" block of the history list, from one tab of its own with three more beside it: two closed and listed newest first with their titles and addresses under a heading of its own, the list opened in the same pass as a close keeping the keyboard; the arrows, Home and End through both blocks and Enter in the empty search box; a search hiding the block; a row reopening the tab it showed, into its group, after another tab was closed meanwhile; a refused open keeping the entry at its place; a row whose tab has left the list opening nothing; a row's × arming, a held Enter pressing nothing there or on a visit's row, then forgetting that tab alone, its visit staying; a private window showing no block, reopening and forgetting nothing; a settings tab reopened from its row, named, where it was; a tab of a container named on its row and coming back in that container from the row and from Ctrl+Shift+T; nothing opening, from either, for a container that is gone; deleting a container dropping its closed tabs; "Delete all history" emptying it | 30 | not measured |
| `vertical-tabs` | 782-831 | the tab column (`vertical_tabs`), where the UI webview covers the whole window behind the page: on pages that repaint all the time (CSS animation, canvas, video) and with the UI webview painted over, the column switched on with a message up, a tab switch, the menu and an extension pop-up over the page, a message (filled, so it does not pass for a page title), the full screen notice (also left while it is up), a narrow window, reader view, the settings tab, a second and a private window: the UI webview is never over the page, neither in the window's picture nor for the mouse, nor on the screen wherever the window is what the screen shows; one step raises it on purpose to show the checks would see that; switched off again from a second window while the first shows its full screen notice, which stays; then, switched on from the settings page, a column of thirteen tabs with a pinned one, a group and a long title on a container tab: scrolling, the arrow keys, a tab's and a group's menu kept inside the window, dragging past the pinned tab and into and out of the group, the width from the keyboard, a drag and out-of-range values, folded and unfolded, the container named in its row and, folded, in its tooltip and accessible name, the new tab button's container list beside it, what is saved, and switched off again; a close question stays open while the column is switched | 38 | not measured |
| `gesture-pins` | 832-837 | what a page and a UI webview may not do: picture in picture on a page whose `Permissions-Policy` forbids it says so and leaves the page without a user gesture; a script cannot take the strip or the overlay to another page of the UI; the error page is written without a user gesture; a page brought back after its webview was lost stays under the message line | 6 | not measured |
| `group-details` | 838-854 | from one tab of its own with two more beside it, the last two in a group at the end of the strip: a drag that stops short of the group's end keeping the tab in it, as does a small slip from a press at its far edge, one past the end taking it out without moving it, the same for the group's only tab, which ends the group, and both again down the tab column; a collapsed group's chip showing the speaker while a hidden tab of it plays (the pages' reports are made up), also with a muted one before or after it, crossed while all that play are muted, in its accessible name and tooltip too, and neither while the group is open or once the sound stops | 15 | not measured |
| `robust-files` | 855-861 | what stays usable when something fails: a screenshot that cannot be renamed keeps its `.part` name, and the message line names it and its folder as text; a second start while this instance is marked quitting and too busy to answer (the UI thread sleeps 11 s on purpose) keeps waiting, then hands over and gets a new window; a download folder chosen in the settings is looked for off the UI thread, used if it is there and refused if not, and the settings page says which | 8 | not measured |
| `defaults` | 862-876 | the settings' default-browser row, told each state in turn: the button where Taser is registered, a click asking for the fixed Default apps address (recorded, never opened), no button where Windows has no entry, another copy's path named, and the run's own registry keys reading as not registered; then the user's own search engine, added, refused over plain http, chosen, asked for by `@c` (nothing is loaded), searched with from the new tab page's box (the tab's address, on the test host example.com) and removed | 11 | not measured |
| `bookmark-folders` | 877-900 | bookmark folders, from one tab of its own: a folder made in the list, offered by the editor and chosen for a bookmark, opened with the right arrow, renamed with its bookmark, asked about before deleting with the count and kept on Escape, then deleted with its bookmark; a refused name leaves a search alone and the folder then made ends it; a folder made with a row's "+", empty folders deleted without a question, the files read back | 13 | not measured |
| `address-basics` | 901-948 | the menu of Taser's text boxes, never shown on screen and with a stand-in for the clipboard: Shift+F10 in the address bar offering Taser's five entries, "Paste and go" opening the address and refusing a `javascript:` one, "Select all", no menu on a button, and no "Paste and go" in the history search; then Ctrl+click on a history row and a middle click on a suggestion each opening a tab behind, Alt+Enter opening a new tab with the suggestions down and up and refusing a `javascript:` address; Ctrl+F5 reloading past the cache (a loopback page tells what it was asked) and sending a posted form no more often than F5, Ctrl+K leaving "? " in the address bar and Ctrl+Shift+Delete showing the privacy settings; Alt+Enter from a container tab and Ctrl+click on a "Switch to tab" row staying in the container; the engine's own "paste" (the page takes it for itself, so the clipboard is not read) leaving "Paste and go" with the address bar as it was, and a paste with no text refused | 19 | not measured |
| `tab-actions` | 949-979 | the tab menu, from one tab of its own with three more beside it, the first pinned: Reload, Duplicate, "Close other tabs" and "Close tabs to the right" offered and all of the menu fitting; a duplicate right after its original and shown; a reload making a new page; "Close other tabs" asking first, sparing the pinned tab and leaving one entry that one Ctrl+Shift+T brings back in order; "Close tabs to the right" counting tabs hidden in a collapsed group; nothing to close offering neither; then "Move to window": the row for a second window, a window number of no window moving nothing, the page not loaded again in the other window, which comes forward, a window's only tab moving back and the emptied window closing; then a closed window: one entry, brought back by one Ctrl+Shift+T and by its history row with its order, pin, group, container and shown tab, and a closed private window leaving none | 21 | not measured |
| `full-page` | 980-993 | the full-page screenshot, on a local page higher than the window and with a screenshot folder of its own: the menu item saving a PNG as wide as the view that has the top and the end of a page whose height follows its width, saying where, with the page left scrolled and its scrollbar back; asked twice, taken once; another tab put on top before it is ready, still the picture of the tab asked, with its scrollbar back when it is shown again; the tab moved to a second window meanwhile, said in the window that asked with its scrollbar back; asked in a window that closes meanwhile, said in the tab's; the settings tab refused; on the test hosts' article in a low window, all of the reader view | 12 | not measured |
| `passwords` | 994-1003 | saving passwords, on a sign-in page of the run's own: off by default in every page and in the settings, and nothing offered after a sign-in; turned on from the settings page, reaching every page and `settings.json`, never a private window, new or already open; then a sign-in bringing up a window of WebView2's, its offer to save (seen, not clicked, so nothing is saved); "Delete all saved passwords", asked first, saying it is done; turned off again | 10 | not measured |
| `back-forward` | 1004-1014 | the lists of the Back and Forward buttons, on three loopback pages opened one after the other: a right click on Back listing the two pages before, nearest first, with the list's name and the focus in it; its second row opening the first page; Forward's list after it, inside its window; a list closed before a row is chosen, or before the answer comes, doing nothing; Esc giving the focus back to the button; a new tab taking the list down | 15 | not measured |
| `clear-range` | 1015-1022 | "Clear browsing data" for a part of the time, on a loopback page: a clear of what is newer than now keeping the page's cookie; the question in the settings listing its five ranges with all time chosen and focused, also after another choice was cancelled; the last hour taking the cookie and a visit of now, in memory and in the file, and keeping a visit two hours old, with the message that says so | 9 | not measured |
| `smooth-tabs` | 1023-1026 | with three tabs: a dragged tab under the pointer, and the one it passes sliding to its place from where it was seen (not with reduced motion); nothing left of the drag once it is dropped; a press 3 px above or below a toolbar button being the button's, and the address box's middle still the address; the menu's four corners cut and its edges between them whole; two tabs left for the next suite | 5 | not measured |
| `parallel-download` | 1027-1028 | a 52 MiB download from a loopback server that takes range requests and sends each connection slowly: range requests arriving while the first is still being sent, each naming the file's version, no request sent the whole file, and the file on disk the same as the one served; a download a page opens in a new window, followed to its end after WebView2 closed that window; two tabs left for the next suite | 7 | not measured |
| `browser-import` | 1029-1039 | importing from another browser, from a made-up Chrome profile under `<XB_SELFTEST_DIR>\Browsers` (where a self-test build looks for other browsers) and the fake store: bookmarks with their folders and without a script link, history, an extension installed without a question, a package of another id refused and named, a switched-off and an unpacked one left alone, the message, the history copy deleted and the made-up profile untouched; a second run adding nothing; an extension the store fails on kept for the next start, which leaves one removed in between alone; the history copy going with a history clear, also after a start that only tidies up; a clear while the other browser's history is being read, which brings none of it; an extension still to install kept when the question about it closes unanswered, and dropped on Cancel or Esc | 18 | not measured |
| `newtab-look` | 1040-1051 | the new tab page's look, from one tab and a new tab page: a shortcut of your own, the clock and a colour chosen with the settings page's controls and shown by the page; a made-up picture picked without the file dialog, scaled, kept in the profile without its source being recorded, and shown; one row of tiles with the most visited sites, the name and the search box hidden, the picture still there; "Remove picture"; "Back to default" keeping the shortcut and its remove button restoring the defaults; then back to the new tab page | 9 | not measured |
| `theme` | 1052-1062 | the theme color and corners, chosen on the settings page: a ready color reaching the settings page, the strip and the windows' backgrounds, saved in `settings.json` and taken into use from it as a start does; a color code that is not `#rrggbb` refused and left in its field; an own color reaching a new tab page and a page loaded afterwards; square and round corners, on an open new tab page (which keeps a style sheet that is not Taser's), the overlay, an error page and a second window too; back to the defaults, saved and drawn everywhere, the own color kept | 19 | not measured |
| `shortcuts` | 1063-1075 | the "Keyboard shortcuts" settings, from one tab with a second beside it: every action listed with its keys and the tooltips showing them; the wait for keys announced; AltGr refused and running nothing; keys another action has named and moved, the tooltips and the list following; the main menu keeping its keys; "Reset all shortcuts"; a press of the pointer on another row's button (events from script) moving the wait there; leaving the tab ending the wait. The keys are handed to the app as the native key handler would hand them, not typed | 13 | not measured |
| `bookmarks-bar` | 1076-1091 | the compact density and the bookmarks bar, with made-up bookmarks: the lower rows with every click area of the tab bar and the toolbar 24 px or more and the page right under them; the bar under the toolbar, folders first and then the newest, what does not fit in the overflow list; Esc back to the bar; a folder's list; the button saying while its list is open; new site icons on the same buttons; an item's menu and its Open; Ctrl+Shift+B off and on; the arrows, Home and End; a panel and an extension popup closed when the rows change; "only on the new tab page" hidden on another page, shown on a new tab and gone when it goes to an address; the defaults saved again | 22 | not measured |
| `toolbar-buttons` | 1092-1110 | which toolbar buttons show, with two windows and an extension with a popup: Home turned off and moved on the settings page's controls, saved and drawn in both windows, the keyboard staying on the button and the move announced; the extensions button moved left of the address bar and then turned off while shown; a made-up download showing the button that is turned off, which stays while it is paused and goes when it ends; "Back to default" restoring both windows; then, in one window, the menu's two rows standing in: "Extension pop-ups" opening a list that stays up with the keyboard in it, Esc giving it back to the menu button, and "Home page" going home | 16 | not measured |
| `wallpapers` | 1111-1127 | the ready wallpapers, from one tab and a new tab page: one chosen in the settings page's gallery, saved, switching the theme color to "Match the background" and reaching the strip and the new tab page, whose parts line up as one picture (by their boxes, in horizontal and in vertical tabs); the page refused the image from `xb.ui`; the light and the dark scrim; the switch taking it off the strip and leaving it on the page; none in a private window's strip; a made-up picture of your own worn and continued the same way and giving the theme its color; "Back to default"; screenshots of the strip and the page for a person to judge | 18 | not measured |
| `customize` | 1128-1164 | the "Customize" panel, from one tab and a new tab page: the strip button, there beside a new tab page only; the panel docked at the right with the page beside it and the keyboard on its title; dark, the density and a wallpaper chosen there showing on the page and the strip at once; staying up through those and beside the tab column; a narrow window scrolling it; Esc and the close button giving the keyboard back to the button that opened it; the menu's row opening a new tab page first; a tab switch and leaving the new tab page closing it; a picture of your own taken without the file dialog while it is up; "Back to default" keeping that picture; suggestions and the downloads page taking its place; "All settings" bringing a settings tab left at another part to "Appearance"; the same in a private window, whose panel a choice made in the first window redraws; screenshots light, dark, with vertical tabs and narrow; it ends on its own tab, the look as before | 29 | not measured |
| `bookmarks-drag` | 1165-1184 | dragging on the bookmarks bar, with made-up bookmarks and drag events made in the strip (no real pointer): items and the page's icon draggable, the mark where an item lands, a reorder drawn and saved, a folder outlined and an item moved into it, a cancelled drag, a dropped link and the page's icon bookmarked, a `javascript:` link refused and the message line saying so, a drop elsewhere on the strip stopped, "Move left" from the item's menu with the keyboard staying on the item, the order in the file | 15 | not measured |
| `webrtc` | 1185-1189 | the "Network address in calls (WebRTC)" setting, from one tab: standard at first, each choice clicked on the settings page held and saved in `settings.json`, the page drawn from it, and standard again. What a choice does to a page needs a restart and is not in it | 5 | not measured |
| `split-view` | 1190-1244 | two tabs side by side: joined from the tab menu; both pages shown inside their outlines with the divider between them; a press in the other page (the message sent by script) making its tab active and the address field following; the shortcut to the other side; the divider moved by the command, a double click and the arrow keys; switching away and back; screenshots in dark and light, the active pane's outline thicker; the pair in the session file; a narrow window showing the active page alone; full screen; closing one half; a second window's pair closed with it and brought back with Ctrl+Shift+T; focus without a press changing nothing and the keyboard handed back (to the page, the address bar with what was half typed in it, an open quit question, an open menu), each take, made by the app on the page's view, shown to have raised a focus event and to have had a keyboard to take; `focus()` called by the pane's opener leaving the keyboard with the active page (WebView2 moves nothing for it); keys pressed in the other pane ignored; a pane that keeps taking the keyboard separated, and the tab not holding it when the opener calls `focus()` once it is out of sight; a window the other pane opens with a gesture and no press staying behind; the "Customize" panel opened beside a pair, which leaves the new tab page alone with the panel at its right and the keyboard staying in the panel when the other half's view is focused, both pages back when it closes | 46 | not measured |
| `identity` | 1245-1251 | sites told Chromium and Taser, not Microsoft Edge, from one tab and a loopback page: its own request and its image's headers, what its script reads; a frame of another site (its own headers, those of the script and image its HTML names, what it reads a moment later) and a worker; a window the page opens at another site (its headers, its image's, what its first script, a later one and a frame in it read); the same page in a private window; the engine's answer kept for the next start | 11 | not measured |
| `empty-windows` | 1252-1259 | windows a page opens empty (`window.open('')`), from one tab and the two servers of `popups`: refused without a click; with one, a blank tab linked to its opener and hardened like any tab, which the opener writes into and then sends to an address; its page told the browser is Taser, posting back, closing itself and giving the screen back; one sent at once to an address with a tracking parameter showing the cleaned address, still linked; one that cannot be held opening no tab; a `file:` address opening no more than an empty tab | 15 | not measured |
| `workspaces` | 1260-1276 | workspaces, from two tabs: no button in the strip without any; the panel opened from the main menu, with its note; a new one shown with a new tab and the keyboard in its name field, the name typed (by script) on the strip's button; the other's pages open but hidden, a tab one of them opens staying with it, back with the shortcut and not loaded again; a tab sent over from its menu; both in the session file and back from it, the hidden one's page not loaded; a row of the panel; the last tab closed leaving a new one; deleting, with its question | 18 | not measured |
| `page-menu` | 1277-1287 | Taser's entries in the menu of a web page, opened with Shift+F10 and kept closed by the test, which reads what it holds and selects an entry: a link's entries in order, WebView2's new window entry gone; the link in a tab behind, beside the page, in a private and in a new window; the selected text's search after "Copy", opened in front; an image in a tab behind; no split view on a pinned tab; none of the entries on a `javascript:` link | 11 | not measured |
| `tab-release` | 1288-1291 | long-asleep tabs, from one tab, two behind it on a tall loopback page and the times cut to half a second: the one nobody touched loses its page and keeps its tab, title and address; the one given a user gesture sleeps on; the first, selected, is loaded and scrolled where it was | 3 | not measured |
| `hung-page` | 1292-1302 | a page whose script does not let go, from one tab: "Page not responding" in the address box once it is pressed, and the mark gone, with the page kept, when the script ends; one that never ends, with a window it opened in the same renderer: the mark's "Reload" brings the page back, and the window, marked as crashed, comes back with Ctrl+R | 8 | not measured |
| `reading-list` | 1303-1318 | the reading list, from one tab: a page added from its tab's menu and a link from the page's menu, under its text; the panel opened from the main menu, the last added first; one marked as read, the other opened from the panel, which marks it as read; the list in its file; a row removed; the page in front added again; one opened from the panel in a private window, which stays unread; then the last tabs close | 12 | not measured |

The times are when the log's last line came in a run of each suite alone on a
hosted runner, the same to within a second in two runs (the whole self-test's:
+561 and +563 s). A suite that is entered (below)
starts its first step about 2.3 to 2.9 s in.

`XB_SELFTEST_SUITES` runs just some, as a comma-separated list with no
spaces: `XB_SELFTEST_SUITES=tabs,overlay`. Unset, everything runs. The suites
always run in the order of the table. A name that is not a suite, an empty
value, an empty name or a name twice stops the run before any window: exit code
2, and `selftest.log` holds one `FAIL selftest-suites` line saying which. The
steps keep their numbers, waits and check names, so a log reads the same in a
suite run and in the full one; `INFO suite <name> begins at step <n>` marks
each suite's start. The last line is still `DONE failures=N checks=M`, and a
run passes only when `M` is what the suites it ran add up to.

A suite that does not follow the one before it in the run (the first of a run
too, unless it starts at step 0, which checks the state of the process start)
is entered first (`enter` in `src/selftest.rs`): one tab on example.net, a
window of 1200x800 neither minimized nor maximized, no overlay open and none
of the update steps' stand-ins, launches going to the recorder. A suite with
`needs_overlay` (`overlay`, `policy`, `extensions`, `settings`, `tab-search`, `language`, `address-bar`, `settings-tab`, `close-zoom-save`, `pip-screenshot`, `reader-view`, `small-gaps`, `containers`, `gesture-pins`, `address-basics`, `tab-actions`, `full-page`, `theme`, `bookmarks-bar`, `toolbar-buttons`, `customize`, `bookmarks-drag`, `split-view`, `workspaces`, `reading-list`:
their steps open the overlay's pages) also gets the overlay built and its page
loaded, as a step sends the overlay scripts at once, and before its first page
has loaded they are lost. The other seven (`navigation`, `tabs`, `page-tools`, `session`, `downloads`, `windows`, `defaults`)
never use the overlay, and are entered without one, as the full run has none at
that point. A step of its own, with a gate, waits until all of that is there.
`enter` and that step run once each, whatever the clock thread sends again
after a slow answer. Suites that follow each other run as they do in the full
run, with nothing between them. Two suites in one process share the profile
(history, bookmarks, settings), as the full run's suites do; the checks that a
suite alone passes are those of the full run's state at its start, which the
steps before it leave, so CI runs each suite alone and the full self-test,
nothing between ("The job" below says when).

What an entered suite starts with is not exactly what the full run leaves:

- `policy` starts, in the full run, with the second tab of step 211 and its
  print preview; entered, with one tab. Its first step closes a second tab if
  there is one, so both reach the same state.
- A suite with `needs_overlay` has the overlay built before its first step.
  The full run builds it at step 147 at the earliest (`overlay`, entered, has
  it from the start, so its first-show time at step 148 is not the full run's)
  and has no overlay for `policy` to start without.
- When two suites that do not follow each other run in one process, an
  overlay the first built stays built for the second, whether it needs one or
  not (the window count at step 64 allows both).
- Step 161 (`overlay`) plants a closed tab when no page was closed before it,
  which is the case when `overlay` starts the run, so
  `history-delete-all-forgets-closed-tabs` proves only that the list is
  emptied, not that a page the user closed is forgotten; the log says so
  (`INFO step 161: no page was closed before it ...`). The full run closes
  tabs well before it.
- Step 258 (`extensions`) reads the start-up reconcile of the extensions,
  which can still be running a few seconds after the start; its gate waits for
  it to be over.

A run that does not end with the last suite is ended by a step of its own
(`finish_run`, after 1.5 s for the last callbacks): it does what the last step
does, so the test hosts' keys are removed and the closing line is written,
and quits Taser.

A new step goes in front of the finale, `FINAL_STEP` (it closes the last tab
and ends a full run), so it joins the last suite, `reading-list`: see the
`xb-selftest` skill for what to update. `reading-list` starts from one tab of
the window (its first step closes what the suite before left), and its last
step before the finale opens the second tab the finale closes: a step added
to it must leave one window with two tabs there.

#### Test hosts

The steps open real names: example.com, example.org, example.net,
duckduckgo.com, www.google.com, www.bing.com, httpbin.org and
www.msftconnecttest.com. A self-test build maps them, inside the browser, to
servers of its own process (`src/testhosts.rs`), so no step's page comes from
a live host. This is Chromium's `--host-resolver-rules`, as the v0.3 design
spike used it (`docs/v0.3-design.md`), with `--ignore-certificate-errors-spki-list`
beside it. `ui::build` adds both to the WebView2 environment's arguments in a
self-test build only; the release build's arguments are `ui::BROWSER_ARGS`
and the switch of the WebRTC setting, if one was chosen. The UI webview creates the one environment that content tabs, the
overlay, popups and extension pages reuse (one browser process per user data
folder), so those arguments reach all of them. The servers are bound before
that webview is made, because the arguments name their ports.

| Rule | Goes to |
| --- | --- |
| a listed name, port 80 | the plain http server |
| a listed name, port 443 | the TLS server whose certificate the browser trusts |
| `www.msftconnecttest.com`, port 443 | a TLS server whose certificate nobody trusts |
| every other name (`MAP * ~NOTFOUND`) | nothing: the name does not resolve. Loopback is excluded, for the self-test's other servers |

The port is part of a rule, which is how the `http://` and `https://` forms of
one name reach different servers. A page says whose it is: its `<html>` has
`data-xb-test-host`, and example.com, example.org and example.net answer with
the title "Example Domain". `/delay/<seconds>` waits that long (10 at most),
as httpbin.org does for the step that needs a slow load. Everything else is a
small page; `/favicon.ico` is a 404.

The TLS server uses Windows' SChannel (`src/testhosts/tls.rs`), since the
project takes no TLS crate. At start-up it makes two P-256 keys with
self-signed certificates; the browser is told to trust the public key of the
first and no other. The second is "a certificate nobody trusts": the HTTPS-only
steps need www.msftconnecttest.com's https to fail, as the real one does (it
answers with another name's certificate), while its http answers. SChannel
does not find an unnamed key held only in memory, so the keys are saved in
the user's key store under `TaserSelftest-<process id>-<name>`, not exportable,
and removed at the end of the run (`finish_run`), by a failed start and by a
panic. The process id keeps a unit test that runs during a self-test (or two
self-tests) from overwriting and deleting each other's keys. A run that is
killed leaves two small files; the next start removes the keys of processes
that have ended, and none of a running one. A key whose process id has been
reused by another process stays until that one ends. The credential SChannel
holds lives as long as the process (each server's thread keeps it), not only
until the key is deleted. The certificates are in no certificate store.

Each server serves at most 128 connections at once (the next ones are closed
unanswered, and `INFO test host connections refused at the limit` in the log
counts them), and a connection has 10 seconds to finish its handshake and send
its request and 10 more to take the answer, besides the delay a `/delay/`
page asks for.

A step that opens a name no rule lists sees it fail, and the run stays off the
live hosts within limits: step 6 fetches www.iana.org, a real host no step
needs, and step 7's `live-host-is-unreachable` must see the fetch fail (it
waits for the fetch to settle). The rules are the browser's own, so they cover
the WebView2 browser the run starts and nothing else. A literal IP address
needs no name and is not covered (no step opens one). A proxy would resolve
names itself, so the browser is started with `--no-proxy-server`. Taser's own
requests (the update check, the Web Store) go through WinHTTP, which the rules
do not touch; the self-test build never makes them (the store is
`webstore::fake`).

If the servers cannot be started, the run stops before its first step with
exit code 2 (the main window is already up and shows briefly) and
`selftest.log` holds one `FAIL test-hosts-start` line with the reason; the
workflow prints it, or the end of `profile/taser.log` when there is no
`selftest.log`.

A step that needs a new name adds it to `SERVED` (or `HTTP_ONLY`) in
`src/testhosts.rs`; a name that is not there does not resolve. `INFO test host
requests` in the log's last lines counts what each server answered.

### The self-test on a hosted runner

Issue 18, looked into on 6 Dec 2026: can a GitHub-hosted Windows runner show
the windows the self-test needs? The `--features selftest` build was run
unchanged in 8 jobs (4 workflow runs) on `windows-latest`, which is Windows
Server 2025 10.0.26100, image `win25-vs2026` 20261129.326.1 (`windows-2025`
is the same image). The throwaway workflow is in the history of the branch
`spike/hosted-selftest`; it is not kept.

**Yes, it can.** A job runs in the interactive console session (session 2,
user `runneradmin`, `UserInteractive` true), so Taser's windows are created
and drawn.

- WebView2 Runtime 158.0.4370.45 is installed on the image.
- The display is 1024x768 (Hyper-V video). Switching it to 1920x1080 with
  `ChangeDisplaySettings` works and changed nothing in the results.
- Of 12 desktop snapshots per plain job (the first three 10 seconds apart,
  then one a minute), Taser's window was in front in 10; in the other two,
  about two minutes into the run, the runner agent's own console window
  was, and no check fails then. All 80 `Taser is the foreground window`
  lines in the 8 logs say `true`, so the self-test's `App::foreground`
  override is not needed.
- The page and strip screenshots have real pixels, and example.com and
  duckduckgo.com were reachable. `19-restored.png` was 0 bytes in all 8
  runs; no check reads the captures.
- No clipboard, CDP, foreground, screenshot or network check failed.
- Time: the log's last line comes at +549 s (process 551 to 556 s), the
  build takes 1 min 39 s to 2 min 42 s, and a whole job 11 min 19 s to
  12 min 38 s.

**Not without failures at first.** 756 to 774 of the 779 checks passed; no
spike job ended `failures=0`. The failures fell into three groups, and each
has been dealt with:

| Cause | Checks | Seen in | What was done |
| --- | --- | --- | --- |
| The image has no `mailto` handler, and the launch question never opens | 14: `external-launch-*`, `launch-*`, `menu-click-answers-the-launch-question-no`, `ext-popup-frame-launch-refused` | all 3 jobs without a handler, none of the 5 with one | The CI job registers a handler under `HKCU\Software\Classes\mailto` (`shell\open\command`) first. The self-test only records launches |
| Taser runs elevated, so it offers no Update (`taser.log`: "Taser runs elevated"): `update-failure-is-drawn`, `update-switch-off-stops-the-update`, `update-stopped-by-the-switch-ends-cancelled`, and then `all-expected-checks-ran` | 3 (+1) | all 8 jobs | Not by how the program is started: `whoami /groups` says `High Mandatory Level` in the job's own step, in a scheduled task with a limited run level and in a program started through `explorer.exe`, and Taser started from that task or with `runas /trustlevel:0x20000` still logged "runs elevated". The self-test build now answers "not elevated" to the update steps (`update::page::override_elevated`, set in step 369, cleared in step 377). Step 369 first checks the page as the real session draws it: "Update" is hidden exactly when the process is not known to be not elevated. `src/update/page.rs`'s unit tests keep covering the elevated path |
| Timing: the check ran before the state it reads had changed | 10 distinct checks, 1 to 8 of them per job, a different set from job to job: `ui-tab-click-activates`, `many-tabs-820px-window-buttons-visible`, `many-tabs-820px-active-tab-identifiable`, `many-tabs-min-width-active-tab-identifiable`, `policy-loopback-page-loaded`, `ext-popup-tabs-query`, `strip-tracking-server-never-sees-them`, `gpc-header-on-page-and-subresource`, `strip-tracking-from-page-links`, `gpc-off-sends-no-header` | all 8 jobs | The test's local servers answered one connection at a time, and WebView2's spare connections, which send nothing, held the real request up for seconds (the privacy server's log showed a request about 20 s late): each connection now has a thread of its own. The steps that read such state also got a gate (below) |

Every failure in every job belonged to one of the three. Why WebView2 skips
the launch question without a handler was not traced; only the handler's
presence was shown to decide it. Step 216 logs whether Windows has a
`mailto` handler (`INFO step 216: Windows has a mailto handler: …`), so a
run without one says why its launch checks fail. Issue 57 was a run, with
the handler, whose launch checks failed once before the steps had gates:
step 217 ran a fixed time after the click, before WebView2's launch request
came (the tab was still loading), and the question was up by step 218. The
gate of step 217 now waits for the question and its request. The timing group was read from the values
in the log (the UI still 1200 px wide two seconds after the resize, the
test server not yet asked, the popup page not yet filled in), not proven;
the server that took one connection at a time is the cause that fits the
server-side ones, and it is not shown for the strip's resize and the click
on a tab. In the first three runs of the job (the same commit) no gate had
to wait: the state was there when the step was asked.

**The job.** `.github/workflows/selftest.yml` is a workflow of its own, not a
job in `ci.yml`: it runs on pushes to `master`, on pull requests and by
hand, and keeps a slow or failing run away from the "CI" checks. A job runs on
`windows-latest`: it installs the toolchain `rust-toolchain.toml` names,
registers the `mailto` handler, builds with `--features selftest`, checks that
a misspelt suite name stops the run (exit code 2, the reason in a log of its
own), runs `taser.exe` with `XB_SELFTEST_DIR` set and a 20 minute limit, and
fails unless the last line of `selftest.log` ends `DONE failures=0 checks=<n>`,
with `<n>` read from `src/selftest.rs`: `EXPECTED_CHECKS`, or the `checks` of
the job's suite. `selftest.log`, the screenshots and Taser's own `taser.log` are
kept for 7 days as the job's `selftest-<suite>-<arch>-<run id>-<attempt>` artifact
(`all` for the whole self-test), and the failing lines are in the job's summary.

**One job per suite on a pull request.** A first job (`Plan`) reads the suite
names from the `SUITES` table, so a new suite needs no change to the workflow,
and the pull request gets one `Self-test (<suite>)` job for each, in parallel
(`fail-fast: false`, so one failure does not hide the others). A push to
`master` and a manual run have one job, `Self-test (all)`, the whole self-test
with `XB_SELFTEST_SUITES` unset. Every job builds its own binary: the
self-test build is never distributed, and an artifact would be a way to get it.
Hosted runners are free for a public repository, and the build each suite makes is why a
pull request's time is the build plus the longest suite, not the sum. Measured
on two pull request runs with all eight suites green (before the whole
self-test was added to them, below): 5 min 7 s and 5 min 12 s from the first
job starting to the last ending, the jobs 2 min 55 s (`session`) to 5 min 5 s
(`tabs`), against 11 min 41 s and 12 min 4 s for the whole self-test in one
job. The counts agree: the `PASS` count at each `INFO suite ... begins` line of
the full run is the sum of the `checks` of the suites before it.

**The whole self-test on a pull request that changes it.** A suite run alone
never meets what an earlier suite leaves behind, so a step that breaks a later
suite only in the full run would show first on `master`. When a pull request
changes `src/selftest.rs`, `src/testhosts.rs` or the `src/testhosts/` folder,
`test-assets/selftest-ext/` or `.github/workflows/selftest.yml`, `Plan` adds
`all` to the suites, and the pull request also gets `Self-test (all)`, the same
job a push to `master` runs. `Plan` finds the files with `git diff --name-only`
between the two parents of the pull request's merge commit (a checkout of depth
2, no third-party action); if it cannot read them, it adds `all` too. Any other
pull request (a change to the browser itself) runs the suites only, as the
whole self-test takes 11 to 12 minutes of a hosted runner (measured above).

**What ARM64 adds to a pull request.** Two jobs on `windows-11-arm`, neither a
required check ("The self-test on ARM64" below): `Self-test ARM64 (all)`, the
whole self-test, on every pull request and every push to `master` whatever
`Plan` says, and `Tests ARM64`. They run beside the x64 jobs, but the whole
self-test is longer than any suite, so a pull request's checks are done when
`Self-test ARM64 (all)` is, not when the longest x64 suite is. Merging does
not wait for them. In the first run (run 48966962749, a pull request that
changed the self-test) `Self-test ARM64 (all)` ran 8 min 6 s and `Tests
ARM64` 3 min 8 s, from each job's start to its end; the jobs also waited in
the runners' queue, which these figures do not include.

**Not required yet.** The job is not among the required checks. It becomes
one after three green runs in a row on `master`, the roadmap's bar; a
maintainer then adds it to the ruleset (the jobs' names, `Self-test (<suite>)`
on a pull request and `Self-test (all)` on `master`; a new suite is a new
name). Until then a red run is a reason to read its log, not to block a merge.
Mapping the test hosts to a local server ("Test hosts" above) was not needed
for a hosted runner to work (the network was fine); it was done for the
roadmap's "no request to a live host". Splitting the self-test into suites
("Suites" above) was done for a faster pull request.

### The self-test on ARM64

Step 2 of "Build and ship Windows on ARM" ([design
note](v0.5-design.md), "A Windows on ARM build (#34)"). Nobody has run
Taser on ARM64 before these jobs; what they show is the first evidence,
and it is written down here only after a run has shown it.

- **`Self-test ARM64 (all)`.** One job: the whole self-test, on every pull
  request and every push to `master`, whatever `Plan` lists (not one job per
  suite: `all` covers them, and it runs beside the x64 suites). It is an
  `include` entry of the same job as the x64 ones (`suite: all, arch:
  arm64`), so the steps are the same: the `mailto` handler, the misspelt
  suite, the 20 minute limit, the `DONE failures=0 checks=<n>` check and the
  artifact (`selftest-all-arm64-...`). The x64 jobs keep their names
  (`Self-test (<suite>)`) and their behaviour.
- **Native build.** The runner's host is ARM64, so `cargo build --release
  --locked --features selftest` makes an ARM64 `taser.exe` with no
  `--target`. `rust-toolchain.toml` is unchanged (it lists the x64 target
  only); the ARM64 jobs run `rustup target add aarch64-pc-windows-msvc`
  after the toolchain install. That line is belt and braces, probably a
  no-op on an ARM64 host, which already has its own standard library; it
  proves nothing. Two steps keep a job from testing the wrong thing: the
  toolchain step stops unless `rustc -vV` says `host:` is the job's own
  triple (the check that proves the target), and `The binary is for <arch>`
  reads the machine field of `taser.exe`'s PE header (0xAA64 for ARM64,
  0x8664 for x64).
- **`Tests ARM64`.** `cargo test --workspace --locked`, once. It first runs
  Setup's test `a_runtime_is_found_only_by_a_real_version`, which asks
  WebView2 itself (`GetAvailableCoreWebView2BrowserVersionString`, the call
  Setup makes) for the installed runtime. If the image has no WebView2
  Runtime, that step fails with "this machine has no WebView2 Runtime"; no
  registry key is read. The self-test jobs have no such step: without the
  runtime they fail at once with no `selftest.log`, and show the tail of
  Taser's own log.
- **Not required, and not hidden.** The ARM64 jobs are not required checks
  (only `check` is, and these are not part of it), and they have no
  `continue-on-error`: a failure shows red, with its log, and does not stop
  a merge. Unlike the design note's sketch, the self-test jobs do not wait
  for `Tests ARM64`: a test that fails on ARM64 for its own reason would
  otherwise hide the self-test, the information this step is for.
- **When they may become required.** After the self-test has passed on
  `windows-11-arm` three runs in a row on `master`, the same bar as x64
  ("Not required yet" above) and the design note's condition for shipping
  ARM64. Until then the roadmap's ARM64 item stays open: step 3, the
  release and the update check, is not done.

### Startup timing

`XB_TIMING=<file>` appends `<milestone> <ms since the OS created the process>`
lines (`window-shown`, `ui-webview-created`, `first-tab-created`, `ui-ready`).
With `XB_TIMING_QUIT=1` also set, the app closes itself once the UI is ready:

```sh
for i in 1 2 3 4 5 6 7 8 9 10; do
  XB_TIMING=timing.txt XB_TIMING_QUIT=1 ./target/release/taser.exe
  sleep 8
done
```

Leave a few seconds between runs: when runs follow each other directly, the
previous run's WebView2 browser processes are still shutting down and the next
start waits about 6 s for them (measured 2026-11-15 on WebView2 157.0.4341.46:
ui-ready ≈6,450 ms back to back, ≈360–420 ms with an 8 s gap, for v0.1 and
v0.2 alike). To keep a run off the real profile, point `LOCALAPPDATA` **and**
`APPDATA` at a scratch folder for that command.

Release build, 10 runs after one warm-up, 8 s apart, scratch profile, one
blank tab, median (ms since process creation):

| | binary | window-shown | ui-webview-created | first-tab-created | ui-ready |
| --- | --- | --- | --- | --- | --- |
| v0.1 (33b478e) | 684,544 B | 50 | 276 | 302 | 308 |
| v0.2 at task 5 (ae74229) | 1,073,152 B | 51 | 293 | 365 | 366 |
| v0.2 final (e966be7) | 1,260,032 B | 50 | 291 | 361 | 362 |
| v0.2 final (ce8fd15), 2026-11-19 | 1,260,032 B | 57 | 305 | 382 | 384 |
| v0.3 final (75bb7c8), blank profile | 1,656,832 B | 54 | 306 | 421 | 421 |
| v0.2 final (ce8fd15), 2026-11-19, second session | 1,260,032 B | 57 | 307 | 385 | 390 |
| v0.3 final (75bb7c8), uBOL installed | 1,656,832 B | 59 | 291 | 428 | 430 |
| v0.1 (33b478e), 2026-12-04 | 684,544 B | 49 | 267 | 293 | 299 |
| v0.2 final (ce8fd15), 2026-12-04 | 1,260,032 B | 56 | 275 | 331 | 332 |
| 0.3.0 release (e244b8a), 2026-12-04 | 1,851,392 B | 58 | 273 | 349 | 349 |
| 0.3.0 release (e244b8a), 2026-12-04, second session | 1,851,392 B | 56 | 266 | 343 | 344 |
| static C runtime (9e7a83f), 2026-12-04, second session | 1,964,544 B | 56 | 269 | 342 | 343 |

The first three rows were measured in one session on 2026-11-17 (absolute
numbers move with machine load: the same builds measured 50–60 ms slower on
2026-11-15, with the same gaps between them). The v0.2 cost at start-up is
creating the first content tab, which grew at task 5
(first-tab-created − ui-webview-created: 26 ms in v0.1, 70 ms in v0.2);
tasks 6–9 added nothing measurable.

v0.3 was measured on 2026-11-19, each row against v0.2 run alternately in
the same session (`startup-timing.sh`): ui-ready is +37 ms on a blank profile
and +40 ms with uBlock Origin Lite installed and on, against a budget of
+100 ms. Nearly all of it is again in creating the first content tab
(first-tab-created − ui-webview-created: 77 ms in v0.2, 115 ms in v0.3 on
the same blank profile); the installed extension adds only a few ms before
ui-ready. `XB_TIMING_QUIT`
closes the app at ui-ready, before the first-run uBOL download starts, so the
blank-profile row has no extension; the uBOL row's profile was filled by one
ordinary start beforehand. The binary is 397 KB larger (CRX3 and manifest
handling, the Web Store and update code, the Extensions page and popups).

The 2026-12-04 rows were measured on WebView2 Runtime 158.0.4370.45, the
first three alternating in one session, the last two alternating in another;
the chart in the README is drawn from the first three. The 0.3.0 row is the
`taser.exe` inside the released `taser-setup.exe` (built by the release
workflow); v0.1 and v0.2 were rebuilt from their commits and came out the
same size as above. Against v0.2, 0.3.0 is +17 ms to ui-ready, again in
creating the first content tab (56 ms in v0.2, 76 ms in 0.3.0). Linking the
C runtime in (`+crt-static`) costs nothing measurable at start-up; built on
the same PC from the same code, it adds 119,808 bytes (1,844,736 →
1,964,544 B; the release workflow's runner builds 0.3.0 6,656 bytes larger
than this PC does).

`build/measure.py start old=<exe> new=<exe>` does the same runs for several
builds in turn, each on a scratch profile (it needs `pip install psutil`). On
2027-01-02 it compared the change to Taser's own browser identity (0f2904a
and the commit after it) with the one before, and with the engine's answer
kept in `engine.json`; two GitHub `windows-latest` runners, median of 10
after a warm-up, ui-ready in ms:

| | runner 1 | runner 2 |
| --- | --- | --- |
| before the identity (ab68dad) | 591 | 465 |
| asking the engine at every start (41adacb) | 666 | 508 |
| the answer kept | 595 | 457 |

### Memory with tabs open

`build/measure.py tabs 6 <exe>` opens ten tabs of a local page that holds
about 30 MB of objects, 3,000 elements, a timer and an animation, and prints
the memory and processor time of all of Taser's processes: with the tabs
just loaded, minimized, restored, and 6 minutes later, with tabs set to sleep
after 5. Measured on 2027-01-02 at 41adacb on a GitHub `windows-latest`
runner, one run:

| | in use | committed | processor, of one core |
| --- | --- | --- | --- |
| one new tab | 144 MB | 134 MB | 1.1% |
| ten more tabs, just loaded | 1,225 MB | 1,322 MB | 6.5% |
| the window minimized | 647 MB | 731 MB | 0.7% |
| 6 minutes later, tabs asleep | 126 MB | 726 MB | 0.1% |

"In use" is memory no other process shares and that is in RAM; "committed"
also counts what Windows has moved out of it. Sleeping empties the RAM but
does not give the memory back to Windows: only closing the page does.

With `src/tab_release.rs`, built with one minute in place of its hour and
measured the same day after 8 minutes, the pages nobody had touched were
closed: 102 MB in use and 210 MB committed, in 9 processes instead of 18. All
ten tabs here are such pages; of a user's own tabs only some are.

Tried and left out: asking WebView2 for its low memory level
(`MemoryUsageTargetLevel`) on every tab as it is hidden. Just after loading,
338 MB were in use instead of 1,225, but half a minute later, minimized and with the pages'
timers running, 615 MB instead of 647, and the committed memory was the same.
Hiding the webviews of a minimized window saved half a percent of one core.

## Icon

`assets/taser.ico` (16, 24, 32, 48 and 256 px) is drawn by
`assets/make_icon.py` (pure Python, deterministic; run it after changing the
design). `build.rs` embeds it in the exe as icon resource 1 without any build
dependency, and the window and taskbar icons load that same resource.

The README's banner and timing chart, and the architecture picture under
"Layout" below (`docs/media/*.svg`, light and dark), are drawn the same way by
`docs/media/make_media.py`. It also writes `social.svg`, the picture a shared link
shows; `social.png` is made from it in a browser, with the command at the top
of the script.

The README's screenshots (`docs/media/screenshot-light.png` and
`screenshot-dark.png`) are taken from a real window by the self-test build,
so they show only its local test pages, never a live site or a real
profile. `XB_SELFTEST_SHOTS=1` runs `selftest::shots` instead of the
self-test: it checks nothing and is outside the suites and
`EXPECTED_CHECKS`. It opens three tabs at 1000x640, the main menu over the
new tab page, and captures the strip, the page and the overlay in light and
then in dark (the appearance is set directly, not through the settings page,
which closes when the window is not in front). `docs/media/make_screenshots.ps1`
puts the parts together and cuts them to the top 548 logical pixels, which
hold the whole main menu with a margin under it (the script refuses a cut
that would split the menu):

```bash
cargo build --features selftest
XB_SELFTEST_SHOTS=1 XB_SELFTEST_DIR="$(cygpath -w /c/tmp/shots)" target/debug/taser.exe
powershell -NoProfile -ExecutionPolicy Bypass -File docs/media/make_screenshots.ps1 -Shots "$(cygpath -w /c/tmp/shots)"
```

It needs the desktop for about ten seconds of fixed waits, plus the time the
pages take to load (no keyboard or mouse input; the window need not be in
front). Each run first deletes the `shot-*` files of the one before, logs a
`FAIL` line for a part it could not take, and the script refuses to write a
picture when a listed part is missing. At a display scale above 100% the
pictures come out larger by that factor.

## Logging

Taser logs with `log!` (`src/log.rs`), not `eprintln!` (only the
self-test's own log and Setup print directly): it writes stderr and
`taser.log`, and hides addresses and the user folder in both. That hiding
is a safety net, not the rule. A `log!` line carries only ids (tab,
extension, process), counts, file names, fixed words and OS error codes;
never a page title, an address, a site's host, typed text, a bookmark or
history entry, or an extension's name. Titles cannot be recognised by any
pattern, so this rule is what keeps them out. An error that can quote
input (serde_json's can) is logged by its kind and position, as
`store::json_error` does.

## Interface text

Everything the user reads (the strip, the overlay pages, Settings, the error
pages, the new tab page, the file dialogs, the start-up and crash message
boxes, the extension permission lines) comes from one table per language:
`src/i18n/<language>.json`, a flat object of `key: text`, embedded in the exe
and read by `src/i18n.rs`. English (`en.json`) is the default and holds every
key. Turkish (`tr.json`) holds every key too, which a unit test checks: the
lookup would show the English text for a key a table leaves out, but none of
ours does.

- **The language in use** is `i18n::current()`, which the `language` setting
  (`system`, `en`, `tr`; `settings::LanguageChoice`) decides: `system` is
  Turkish when `GetUserDefaultUILanguage` (`native::ui_language`) has the
  Turkish primary language, English otherwise (`Language::from_windows`,
  a pure function). It is set when the settings are read at start and when
  the setting is picked, never by a page. It is one atomic any thread may
  read (the file dialogs, the Web Store's worker); a unit test has its own
  per thread, so a test that switches language cannot change another's.
- **Changing it** (`settings::on_command`) sets it, saves, and, if the
  language in use is another one now, reloads what drew its text in the old
  one: the blank tabs' pages are written again (`newtab::refresh`; their
  script sets the box's label and the page's language every time it runs),
  and the strip is loaded again (`App::reload_ui`, the way a failed UI
  renderer is) with the overlay dropped, since both read their text when
  they load, so a half-typed address is lost. When the strip says `ready`,
  every settings tab loads its page again and gets its title in the new
  language (`settings::reload_for_language`); the one the language was picked
  in puts the keyboard on the choice and says "Language changed." when its
  page is back. An error page
  already written into a tab is a finished document and keeps its language
  until the tab is reloaded. Texts Rust asks for when it needs them (the
  dialogs, messages, the fullscreen notice, the site panel) follow at once;
  nothing keeps a translated text between two uses, except the last install
  error in `extensions.json` (below).
- **Case.** No page or style changes the case of a text: Turkish has a dotted
  and a dotless i, and `toUpperCase`, `toLowerCase` and `text-transform` know
  neither ("i".toUpperCase() is "I", Turkish wants "İ"). A unit test
  (`no_page_or_style_changes_the_case_of_a_text`) lists the only uses there
  are (a keyboard event's key, and the first letter of a host name on a
  new tab tile) and fails on a new one. A percentage is `common.percent`
  (`%{n}` in Turkish). Searches (history, bookmarks, open tabs) compare
  through `history::search_fold`, not plain `to_lowercase`, so "I", "İ",
  "ı" and "i" match each other and "istanbul" finds "İstanbul".

- **Keys** are lower-case words joined by `.` and `-`, named for what the text
  is (`strip.new-tab.tip`, `settings.msg.folder-bad`), not for its English
  wording. A key is never built from data.
- **Places.** A text with a value has `{name}` places, filled in one pass; the
  result is plain text and a value is never read again. A count that changes
  the wording is two keys, `<key>.one` (exactly 1) and `<key>.other`, both with
  `{n}`. That is enough for English and Turkish; a language with more forms
  needs a plural rule of its own per language.
- **Rust** asks with `i18n::t("key")`, `i18n::tf("key", &[("name", value)])` or
  `i18n::plural("key", n, ..)`, with the key written out where it is asked
  for, which is what the unit test below can see. A key kept in a constant
  (`site_info`'s `CONN_*`, `SAID_*` and `Kind.name`, which the self-test
  reads too) is invisible to it, so a constant key needs a test of its own,
  like `site_info::every_text_has_its_key`.
- **The four pages** (`ui/index.html`, `ui/overlay.html`, `ui/settings.html`,
  `ui/reader.html`) have `{{key}}` where
  text goes; Rust fills them in, HTML-escaped, when it serves the page.
  The fullscreen notice (`page_tools::notice_parts`) sets the site in bold
  only when the text of `fullscreen.page` starts with `{site}`; otherwise the
  whole sentence is plain.
- **The page scripts** read the rest through `xbT("key", { name: value })`
  (`ui/js/i18n.js`) from `/js/strings.js`, the chosen language over English as
  one frozen object that Rust serves. Nothing is fetched, and what `xbT`
  returns is set with `textContent` or an attribute only.
- **Unit tests.** `i18n::tests` reads the sources: every key they use is in the
  English table (comments do not count), every English key is used, no table
  has a key or a `{name}` English lacks, and no table has a key twice. Each
  call passes exactly the places of its key's English text (a count may leave
  `{n}` out of a form), written out as `&[("name", ..)]` or `{ name: .. }`
  so the test can read them; a text `i18n::t` reads whole on purpose, places
  and all, is listed in the test. So is any call whose key is not written in
  it (`site_info`'s constant keys, whose texts must have no places); any
  other such call fails the test. `ui::tests` checks that both
  pages load `strings.js` and `i18n.js` first.
- **Adding a language** is a complete table, a `Language` variant (the compiler
  shows the matches to extend, `Language::from_windows` among them) and a
  `settings::LanguageChoice` for it, with a row in the settings page and its
  name in itself (`settings.language.<id>`, the same text in every table). A
  table is checked for the places and the markup like the others; a plural
  rule other than "exactly 1" needs `i18n::plural` and `xbT.plural` taught.
- **The self-test** says Windows is English (`settings::WINDOWS_LANGUAGE`),
  so the runner's language changes no result; suite `language` switches to
  Turkish and back and reads the pages, listing any English text of the
  sample keys that is left.

Left in English on purpose: `log!` lines; the technical reason inside some
messages (the `{reason}` of an extension install error, the cause of a failed
start); the bookmark export file; product names (DuckDuckGo, Google, Bing,
"Chrome Web Store"); and the last install error kept in `extensions.json`,
which is stored in the language it was made in.

### Setup's tables

Setup (`installer/`) is a separate crate and keeps its own tables:
`installer/src/i18n/<language>.json`, read by `installer/src/i18n.rs`, a small
copy of the browser's module: the same table format, `{name}` places,
`{{key}}` page syntax, English fallback and page script. It leaves out the
plural form (Setup shows no count), switching the language in use
(`set_current`; Setup picks it once per run) and the self-test helpers. Nothing is shared between the
crates but the page script `ui/js/i18n.js`, which Setup serves as it is. The
same rules apply: keys named for what the text is, never built from data,
English complete, and every table Setup ships holds every English key.
Everything a window shows is a key: the wizard page (`{{key}}` in
`installer/ui/setup.html`, `xbT` and `/strings.js` in `setup.js`), the message
boxes and their caption, the window title, and the few texts Setup writes into
Windows (the shortcut's tooltip, the browser's description in Default apps).
The tests in `installer/src/i18n.rs` mirror the browser's: every table reads
and is well formed, has no key or `{name}` English lacks, holds every English
key and is not English in disguise; every key a source asks for exists and
every English key is used; and the names each `tf` or `xbT` call passes are
exactly the `{name}` places of that key's English text (a text with places must
be asked for by a literal key, so a script may not pick it from a table).
A key kept in a table of a script (`FAILURES`, `REASONS`, `STEPS`) counts as
used when it is written out as a quoted literal there. Code under
`#[cfg(test)] mod tests` is not read, so a key only a test quotes cannot hide
a dead text.

Left in English on purpose: the command-line usage line and every `eprintln!`
(diagnostics a window never shows), the system's own messages that follow a
text (`{detail}`, `{reason}`), the version resource of the exe (its
`build.rs`), and product names.

Setup speaks English and Turkish (`en.json`, `tr.json`). It has no settings of
its own: `i18n::choose`, first thing in `main`, takes the browser's `language`
from the profile's `settings.json` when it is `en` or `tr` (an update or an
uninstall then speaks the language chosen in Taser), and otherwise (`system`,
no file, a file it cannot use, any other value) the Windows display language,
`GetUserDefaultUILanguage` matched by its primary language as the browser does
for `system`, else English. The file is read through `choices::settings_text`,
as leniently and size-capped as the answers are, and never written for this.
The choice holds for the whole run; the unit tests, which never choose, see
English, and a self-test build says Windows is English
(`i18n::windows_language`). The texts Setup writes into Windows (shortcut
tooltip, Default apps description, URL handler name) are in the run's
language; uninstall finds them by key and file path, not by text. Adding a
language is a table, a `Language` variant and its cases in
`Language::from_setting` and `Language::from_windows`.

## Layout

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="media/architecture-dark.svg">
  <img alt="One tao window holding the UI strip webview, one webview per content tab and an overlay webview, all driven by the Rust core over IPC" src="media/architecture-light.svg" width="100%">
</picture>

| Path | Purpose |
| --- | --- |
| `src/main.rs` | window, event loop |
| `src/log.rs` | the `log!` macro: stderr and the size-capped `taser.log` in the profile folder; hides addresses and the user folder |
| `src/exit_log.rs` | the log's lines for failed WebView2 processes, bounded, and for how a run of Taser ended; why the app quits with an error dialog (`Fatal`) |
| `src/app.rs` | owns the state shared by all windows (settings, history, bookmarks, extensions, downloads, the update state, the tab-id counter); webview creation, layout, IPC handling |
| `src/win.rs` | one window's own state (`Win`: the tao window, the strip, the tabs and their webviews, the overlay, the popup, fullscreen and display state) and the set of windows (`Windows`: ids that are never reused, the window focused last, the sticky current one), reached as `app.win()` / `app.win_mut()`; `WinId` and `Origin` name the window an event is for |
| `src/tabs.rs` | pure tab model (order, active tab, placement, JSON) and the tab-id counter |
| `src/tabs/groups.rs` | tab groups in the tab model: membership, collapsing and moves; keeps a group's tabs next to each other |
| `src/tabs/split.rs` | split view pairs in the tab model: which two neighbours are side by side and where their divider is; keeps a pair together |
| `src/tabs/spaces.rs` | workspaces in the tab model: which one is in the strip, the others' strips kept whole, adding, naming, deleting, sending a tab to one |
| `src/workspaces.rs` | workspaces on screen: their UI commands, the panel's view, the tab menu's items, switching and deleting |
| `src/reading_list.rs` | the reading list: its file, its panel's view and UI commands, adding a tab's page or a link |
| `src/split_view.rs` | split view on screen: the panes' frames, what the UI page is told to draw around them, joining, separating and moving between the two, and keeping the keyboard with the active one |
| `src/tab_groups.rs` | tab group commands from the tab menu and the strip's chips, the group menu and closing a group |
| `src/tab_release.rs` | long-asleep tabs: which page may be closed without losing anything, asking it, closing it, scrolling it back when it is loaded again |
| `src/url.rs` | address bar input → URL or search; scheme blocking |
| `src/search.rs` | what the address bar searches with: the chosen engine, the user's own (its checks) and the `@` keywords |
| `src/url_clean.rs` | tracking-parameter removal and the https form of an http address (pure) |
| `src/privacy.rs` | HTTPS-only, tracking-parameter and GPC switches; per-tab load rewrites and http exceptions |
| `src/private.rs` | the private window (#29): what one flag, `Win::private`, changes and where, the profile name, the strip's mark |
| `src/commands.rs` | closed IPC command and shortcut sets |
| `src/keymap.rs` | the shortcuts in use: each action's default keys, the user's own over them, which keys may be chosen (never Ctrl+Alt), how `settings.json` writes them and the interface names them, and the wait for new keys |
| `src/shortcut_page.rs` | "Keyboard shortcuts" in the settings tab: its commands (action names only, never keys), a conflict's question, what the page is told |
| `src/strip.rs` | tab strip extras: reorder, the closed tabs and windows and reopening one (Ctrl+Shift+T, the history list's rows), Ctrl+1..9, mute, pin, the tab context menu (Reload, Duplicate, closing the other tabs or those to the right; "Move to new window", which asks for the window; "Move to window", with a row per other window of the same kind; `App::move_tab` / `App::send_tab` and `native::reparent` do the move) |
| `src/page_tools.rs` | page zoom (keys, indicator, the default zoom), fullscreen (F11, the page's own) and the message line (`say`) |
| `src/close_ask.rs` | the question before closing a window or quitting with several tabs |
| `src/pip.rs` | picture in picture: the script that finds the video, run through the DevTools protocol, and the message for how it ended |
| `src/screenshot.rs` | the screenshot: its name, the thread that writes it (never over a file), the message saying where |
| `src/full_page.rs` | the full-page screenshot (menu): the DevTools calls that draw the whole page, the limits on the picture and the reading of the reply; saved by `screenshot.rs` |
| `src/native/mod.rs` | WebView2 features wry does not expose (keys, crashes, window) |
| `src/native/content.rs` | content-tab hooks: URL, history, loading, the windows a page opens (held until the tab's webview is handed to the page, `NewWindowTicket`), close |
| `src/native/favicon.rs` | tab favicons as checked, size-capped PNG `data:` URLs |
| `src/native/devtools.rs` | one call of the DevTools protocol on a webview, its answer capped |
| `src/native/identity.rs` | asks the engine what it is and tells web content Chromium and Taser: the user agent setting, the protocol's override (frames and dedicated workers included) and the client hint request headers |
| `src/native/edit_menu.rs` | the right-click menu of Taser's own text boxes (Cut, Copy, Paste, Paste and go, Select all) in place of WebView2's |
| `src/native/page_menu.rs` | puts Taser's entries into WebView2's menu of a web page |
| `src/native/capture.rs` | a PNG of what a webview shows (`CapturePreview`), read with a size cap, and the local time |
| `src/native/pixels.rs` | self-test build only: what a window really shows (`PrintWindow`, screen pixels) and the order and hit test of its child windows |
| `src/native/audio.rs` | per-tab "playing sound" state and muting |
| `src/native/suspend.rs` | suspending and resuming a tab's page, seeing that a page asks for a permission, and that a picture-in-picture window is open |
| `src/native/zoom.rs` | per-tab zoom factor: Ctrl+wheel on, change events, set/read |
| `src/native/fullscreen.rs` | a page's element fullscreen (video, `requestFullscreen`) events |
| `src/native/download.rs` | downloads through WebView2's own flyout; SmartScreen left on |
| `src/native/policy.rs` | content-tab policy hooks: certificate errors, external launches stopped, navigation outcome |
| `src/native/error_page.rs` | writes Taser's error page into a tab whose load failed |
| `src/native/privacy.rs` | Global Privacy Control in a tab: the `Sec-GPC` request hook and the `navigator` script |
| `src/native/tools.rs` | settings- and menu-driven WebView2 calls: autofill, password saving, download folder, tracking prevention, Find, Print |
| `src/native/dialog.rs` | the system's Open and Save file dialogs (bookmark import and export, a download's path, the new tab page's picture), on a thread of their own |
| `src/native/picture.rs` | decoding the new tab page's picture and writing its JPEG copy, with Windows' imaging component (WIC) |
| `src/history.rs` | history file: append, bounded read, compaction, ranking, delete, clear data |
| `src/quit.rs` | the work of a quit, and of Windows ending the session: the last saves, stopping an import, clearing on exit, and how long each step may wait |
| `src/exit_clear.rs` | clearing browsing data at quit, and at the next start after a crash (`exit-clear.json`); clearing every profile, container ones included |
| `src/containers.rs` | containers: `containers.json`, the settings tab's commands (`ContainerCmd`), deleting one and its profile |
| `src/overlay.rs` | third child webview for popups (suggestions, history, bookmarks, menu, site information, launch and store questions, Extensions, the update page); placement and closing |
| `src/bookmarks.rs` | bookmarks file (re-checked on load, read off the UI thread), star state, Ctrl+D editor, Ctrl+Shift+O list with import and export, bookmarks as a suggestion source |
| `src/bookmarks/folders.rs` | bookmark folders: `bookmark-folders.json`, the list as a tree, making, renaming and deleting, the editor's choices, the `bm-folder-*` commands (`FolderCmd`) |
| `src/bookmarks/bar.rs` | the bookmarks bar: its items per window, the folder and overflow lists, the item menu, Ctrl+Shift+B, the `bm-bar-*` commands (`BarCmd`) |
| `src/bookmarks/arrange.rs` | the bar's order as the user arranged it: the moves and drops that change it |
| `src/bookmarks_html.rs` | the Netscape bookmark HTML file: a capped parser for imports, the writer for exports |
| `src/browsers.rs` | the browsers that can be imported from (a closed list), where their profiles are and which are there; Setup uses it too |
| `src/import.rs` | importing from another browser: when it runs, what is kept for a later start, the store installs, the message |
| `src/import/chromium.rs` | the other browser's JSON files: which profile, bookmarks, extension ids; all of it untrusted and capped |
| `src/import/history_db.rs` | its `History` database, read from a copy with Windows' `winsqlite3.dll` |
| `src/nav_list.rs` | the lists of the Back and Forward buttons (right click): the tab's history over DevTools, its rows, and the one chosen |
| `src/page_menu.rs` | the menu of a web page: which entries a link, an image and a selection get, and what choosing one does |
| `src/menu.rs` | main menu (⋮, Alt+F, Alt+E): items call what their shortcuts call |
| `src/downloads.rs`, `src/downloads/list.rs` | the downloads: counts for the strip button, the list of rows (joined across a retry or a resume), the page's commands, Open and Show in folder, Ctrl+J; `list.rs` is the row model and which types keep WebView2's flyout |
| `src/downloads/ask.rs` | "Always ask where to save files": the downloads waiting for the Save dialog, one at a time |
| `ui/js/downloads.js` | the downloads page: rows drawn from text, the keyboard kept on its row |
| `src/sleep.rs` | sleeping tabs: which tab may sleep, suspending it when its time comes, waking it |
| `src/settings.rs` | `settings.json`: engine, startup, home page, autofill, saving passwords, download folder (with its checks), default zoom, the close and save questions' switches, tracking prevention, privacy switches, language; the settings tab: its sections, its commands (`SettingsCmd`), drawing it in every window |
| `src/theme.rs` | the theme color and corner shape: the ready colors, the light and dark palettes made from one color with their contrast held, the style sheets for Taser's own pages |
| `src/wallpaper.rs` | the ready wallpapers: the closed set, each one's name, color and drawing (embedded from `assets/wallpapers/`), and the image the strip shows, served at `xb://ui/wall/` |
| `src/newtab.rs` | the new tab page written into blank tabs: wordmark, pill search box, most visited sites and bookmarks as round shortcuts, each with its site icon (`siteicons`) or a letter |
| `src/customize.rs` | the "Customize" panel: its commands (`CustomizeCmd`, which takes only the settings page's choices about the look), when it opens and closes, its place at the right edge and its view |
| `src/newtab_look.rs` | the new tab page's choices: the `newtab` settings, the `st-nt*` commands of the settings tab, your own shortcuts, the thread that picks, reads and removes the picture |
| `src/newtab_picture.rs` | the picture as untrusted input: its kind and size from its headers, the caps, the kept copy and the color it has most of |
| `src/error_page.rs` | error status → error page text, and the script that shows it |
| `src/policy.rs` | security indicator, certificate-error memory, external-launch question |
| `src/site_info.rs`, `src/native/site.rs` | the site information panel: a site's permissions (read, set) and deleting its data |
| `src/site_list.rs` | the settings tab's "Site permissions": the sites with saved permissions (grouped, checked, capped), resetting one and deleting its data |
| `src/autostart.rs` | "Open Taser when Windows starts": the value under the user's `Run` key and Windows' note that it is off; also built into Setup, which removes it |
| `src/default_browser.rs` | "Make Taser the default browser": what Setup's registration and Windows' current default say (read only), and opening Default apps at Taser |
| `src/siteicons.rs` | the new tab page's site icons: kept by site from the icons tabs got, read, written and capped on their own thread, not recorded for a private window, cleared with the history |
| `src/extensions.rs` | `extensions.json`, install/remove/enable, start-up reconcile with WebView2's list |
| `src/native/extensions.rs` | WebView2's extension calls (add, list, enable, remove) on the content profile |
| `src/ext_ui.rs` | the Extensions page and the strip's extensions button; which `chrome-extension://` pages a tab may load |
| `src/popup.rs`, `src/native/popup.rs` | an extension's popup: its webview, placement, what closes it, what it may not do |
| `src/update.rs` | the daily check for a newer Taser: `update.json`, GitHub's latest release, versions |
| `src/update/page.rs` | the update page, the menu's update row and the menu button's dot; asking again, downloading, holding or starting Setup |
| `src/update/download.rs` | a newer Setup: download, `SHA256SUMS.txt` check, the `update\` folder, a held-open checked file, starting it |
| `src/webstore.rs` | Web Store install, removal and update jobs, the question, the daily check |
| `src/firstrun.rs` | first-run uBlock Origin Lite: Setup's answer, state, one install, never again after removal |
| `src/cws.rs` | Chrome Web Store: detail-page ids, download and update-check URLs, update answers, permission text |
| `src/net.rs` | HTTPS GET over WinHTTP: redirects checked by hand, size and time limits |
| `src/crx.rs` | CRX3 signature check and safe unpacking |
| `src/ui.rs` | embedded UI assets, custom protocol, CSP; fills the pages and serves `strings.js` from `i18n` |
| `src/i18n.rs`, `src/i18n/en.json`, `src/i18n/tr.json` | the text tables (one JSON file per language, English the default; Turkish complete too), the language in use, lookup with English as the fallback, the `{{key}}` page fill, the script of strings for the pages; "Interface text" above |
| `src/store.rs` | versioned JSON files: atomic writes, `.bak`, corrupt-file recovery |
| `src/session.rs` | what is saved (tabs, window place), when, and restoring it |
| `src/identity.rs` | what web content is told the browser is: the engine's answer checked and renamed (pure) |
| `src/instance.rs` | single instance: mutex, hand-over to the running window |
| `src/toolbar.rs` | which of the toolbar's optional buttons show and in what order: the closed set of buttons, the settings page's commands, the lenient read of `settings.json`'s `toolbar` (pure) |
| `src/top_rows.rs` | the heights of the rows along the top of a window, which the page and the popups are placed from |
| `src/timing.rs` | opt-in startup milestones (`XB_TIMING`) |
| `src/selftest.rs` | in-app scenario test (`--features selftest` only) |
| `src/testhosts.rs`, `src/testhosts/tls.rs` | the self-test's test hosts: the browser arguments that map them, the http server, the TLS server on SChannel (`--features selftest` only) |
| `site/` | the website, in English: `index.html`, `site.css` and `site.js`, in the style of https://utkukaansck.xyz, which links to it (its two fonts and their licences are in `site/fonts/`); copied by `site/build.py` into `site/dist/` (not committed) together with the app's own `ui/dist/app.css` and `docs/media/social.png`, the picture shared links show; published by hand with `.github/workflows/site.yml`; the code sample on the page is taken from `src/url_clean.rs` at build time; no packages, not part of the app |
| `ui/` | UI strip (HTML, vanilla JS, Tailwind source + build) |
| `ui/js/i18n.js` | `xbT`: the pages' text by key from `strings.js`, with `{name}` places and counts; it has no classes, so no `@source` line |
| `ui/overlay.html`, `ui/js/overlay.js` | overlay page: suggestion rows, history list and its recently closed tabs, launch question |
| `ui/js/suggest.js` | address-bar side of suggestions (keys, selection, restore) |
| `ui/js/bookmarks.js` | the star (UI page), the editor and the list with its folders and import/export result line (overlay page); keeps no state |
| `ui/js/bar.js` | the bookmarks bar in the UI page: its items, what fits, the keys along it; draws and reports only |
| `src/reader.rs`, `src/reader/article.rs`, `src/reader/extract.js` | the reader view: its webview over the tab's page, its commands; the checked article (closed set of blocks, limits, links); the extractor, run in an isolated world of the page |
| `src/native/reader.rs` | the DevTools calls that make the isolated world and run the extractor in it |
| `ui/reader.html`, `ui/js/reader.js` | the reader's page: draws the article with `createElement` and `textContent`, reports `rd-*` commands |
| `ui/js/menu.js` | the menu page in the overlay; draws and reports only |
| `ui/js/reading.js` | the reading list's panel in the overlay; draws and reports only |
| `ui/js/spaces.js` | the workspaces panel in the overlay; draws and reports only |
| `ui/js/wallpapers.js` | the wallpaper gallery: a radio group of thumbnails with their names, drawn from the view Rust sends; reports the choice only |
| `ui/js/customize.js` | the "Customize" panel in the overlay: draws the view Rust sends into its radio groups and switches, reports each choice as `cz-set:<settings command>` |
| `ui/settings.html`, `ui/js/settings.js` | the settings page, shown in a tab (`taser://settings`) in the UI profile: sections in a sidebar, a search box, the settings; draws and reports only |
| `ui/js/security.js` | draws the connection indicator Rust decides; its button opens the site panel |
| `ui/js/site.js` | the site information panel (overlay); draws and reports only |
| `ui/js/update.js` | the update page (overlay): the versions, the release notes as text, progress and failures; reports its buttons only |
| `ui/js/extensions.js`, `ui/js/ext-button.js` | Extensions page and the extensions button's list (overlay), the button (strip) |
| `ui/js/extask.js`, `ui/js/webstore.js` | the store question (overlay) and the address box's "Add"/"Remove" button |
| `docs/` | the spec (install, features, privacy and security, extensions, this page; index in `docs/README.md`), v0.2 and v0.3 design notes, manual test checklists, v0.3 licensing note |
| `assets/` | app icon and the script that draws it; the wallpapers (`wallpapers/*.svg`, 2560x1440) and the script that draws them, `make_wallpapers.py` (the drawings are never hand-edited) |
| `.cargo/config.toml` | links the C runtime into both exes (`+crt-static`) |
| `deny.toml` | what `cargo deny check` allows: advisories, licences, sources (CI runs it) |
| `rustfmt.toml`, `.gitattributes`, `.git-blame-ignore-revs` | formatting (120 columns), LF line endings, the formatting commit `git blame` skips |
| `build.rs`, `build/res.rs` | embeds the icon, the version (Properties > Details) and, for Setup, its manifest in the exe; stops a release build without `+crt-static` |
| `build/measure.py` | measures start-up, and memory and processor time with tabs open, of release builds ("Memory with tabs open") |
| `build/make_notices.py`, `build/licenses/` | writes `THIRD-PARTY-NOTICES.txt` from `Cargo.lock`; licence texts two crates do not carry |
| `THIRD-PARTY-NOTICES.txt` | licences of every crate built into the exes (generated) |
| `CHANGELOG.md`, `SECURITY.md` | what each release changed; how to report a security problem |
| `CONTRIBUTING.md` | how to build, check and send a change |
| `ROADMAP.md` | what is planned next, as outcomes |
| `rust-toolchain.toml` | the exact Rust release CI and releases build with, its components and target; `rust-version` in `Cargo.toml` is the oldest one the `msrv` job still builds with |
| `.github/workflows/` | `ci.yml` lint and tests on Windows, the `msrv` build with the oldest Rust, and Taser's lint and tests on macOS; `release.yml` a draft release for a `v*` tag; `claude.yml` Claude's answers to "@claude" |
| `.github/dependabot.yml` | weekly, grouped update pull requests for Cargo (the WebView stack apart) and GitHub Actions, a week after each release (security updates at once) |
| `.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/` | pull request and issue forms |
| `.github/CODEOWNERS`, `.github/rulesets/` | who reviews pull requests; the branch and tag rules to import in the repository settings |
| `installer/src/` | Setup: `main.rs` command line and dispatch, `i18n.rs` and `i18n/en.json` its own text table, `wizard.rs` window and webview, `page.rs` the wizard's pages and commands, `choices.rs` the answers and the `settings.json` merge, `install.rs` files, shortcuts and registry, `uninstall.rs`, `system.rs` Win32 calls, `paths.rs`, `cli.rs` |
| `installer/ui/` | the wizard page (`setup.html`, `setup.js`; its fixed text is `{{key}}`, the rest comes through `xbT`); styled by `ui/dist/app.css` |
| `installer/build.rs`, `build/exe_path.rs` | packs the compressed `taser.exe` and notices, the logo and the version into Setup; `exe_path.rs` finds the `taser.exe` of the same profile from `OUT_DIR` (unit tests run with Setup's) |

Profile data lives in `%LOCALAPPDATA%\Taser`.
