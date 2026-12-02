<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/banner-dark.svg">
  <img alt="Taser: a light, minimal desktop browser in Rust on WebView2" src="docs/media/banner-light.svg" width="100%">
</picture>

**Light, minimal desktop browser in Rust on the system WebView (WebView2 on
Windows), built with `wry` + `tao` only.**

[![Rust 2024](https://img.shields.io/badge/Rust-2024_edition-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![WebView2](https://img.shields.io/badge/WebView2-system_runtime-2f62e9?logo=microsoftedge&logoColor=white)](https://developer.microsoft.com/microsoft-edge/webview2/)
[![Windows](https://img.shields.io/badge/platform-Windows-0078d4?logo=windows&logoColor=white)](#requirements)
[![Binary](https://img.shields.io/badge/binary-1.84_MB-1e40af)](#startup-timing)
[![ui-ready](https://img.shields.io/badge/ui--ready-%E2%89%88420_ms-15803d)](#startup-timing)
[![License: MIT](https://img.shields.io/badge/license-MIT-52525b)](LICENSE)

[Highlights](#highlights) · [Install](#install) · [Build and run](#build-and-run) · [Shortcuts](#keyboard-shortcuts) · [Privacy](#privacy) · [Extensions](#extensions-v03) · [Data files](#data-files) · [Layout](#layout)

</div>

## Highlights

<table>
<tr>
<td width="33%" valign="top">

### ⚡ Small and quick
One 1.84 MB executable (0.3.0), two crates for the window and the webview, no
framework. The window is usable about 420 ms after the process starts.
</td>
<td width="33%" valign="top">

### 🛡️ Private by default
HTTPS-only, tracking parameters stripped before a page loads, Global Privacy
Control, and WebView2's tracking prevention on "Balanced".
</td>
<td width="33%" valign="top">

### 🧩 Chrome extensions
Manifest V3 extensions from the Chrome Web Store, each package's signature
checked before it is unpacked. uBlock Origin Lite comes on the first start.
</td>
</tr>
<tr>
<td valign="top">

### 🔒 Site information panel
The connection mark opens a panel with each permission (location, camera,
microphone, notifications…) and one button to delete that site's data.
</td>
<td valign="top">

### 💾 Picks up where you left off
Tabs (pinned ones too), zoom and the window's place come back after a restart or a crash.
Saves are atomic, with a `.bak` copy kept. One instance per profile.
</td>
<td valign="top">

### ⌨️ Keyboard first
Tabs, zoom, history, bookmarks and the menu have shortcuts, and the strip,
menu and suggestion list work with the keys alone. AltGr on Turkish layouts always types its character.
</td>
</tr>
<tr>
<td valign="top">

### 🔎 Suggestions that learn
The address bar ranks history and bookmarks by what you typed and visited
often, not by what pages did on their own.
</td>
<td valign="top">

### 🧭 Its own pages
A new tab page with your most visited sites and bookmarks, and its own error
pages, never WebView2's Edge-branded ones.
</td>
<td valign="top">

### 🚪 Pages stay in the browser
A page cannot start another application. `mailto:` and its kind ask first,
and the "Open" button only works after a short pause.
</td>
</tr>
</table>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/timing-dark.svg">
  <img alt="Start-up to ui-ready: v0.1 308 ms, v0.2 362 ms, v0.3 421 ms; binary 0.68, 1.26 and 1.66 MB" src="docs/media/timing-light.svg" width="100%">
</picture>

## Install

Download `taser-setup.exe` from the
[releases page](https://github.com/UtkukaanSCK/Taser-Browser/releases) and run
it. It needs no administrator rights: Taser goes to
`%LOCALAPPDATA%\Programs\Taser` for the current Windows user only, with
`LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` next to it. Each release lists
the file's SHA-256 in `SHA256SUMS.txt`; `certutil -hashfile
taser-setup.exe SHA256` prints the same value for an untouched download.

Before it copies anything, Setup asks four pages of questions, each with
Taser's default already picked:

1. the search engine: DuckDuckGo, Google or Bing;
2. on startup, the last session or a blank tab, and the appearance (same as
   Windows, light or dark);
3. tracker blocking: basic, balanced, strict or off;
4. shortcuts on the desktop and in the Start menu, and whether Taser is
   listed among the browsers in Windows.

The answers go into `settings.json` (`engine`, `startup`, `appearance`,
`tracking`); every other setting in an existing file stays as it is, and a
file Setup cannot read is left alone. Windows lets only the user change the
default browser, so the last page has a button that opens Settings > Default
apps at Taser instead of changing it.

Running a newer `taser-setup.exe` updates Taser in place. The questions start
from the answers in the current `settings.json` and from the shortcuts and
registration as they are now (a shortcut the user deleted is not made again),
and bookmarks, history, sessions and extensions are not touched. Setup
refuses to install while Taser is open. The "Installed apps" entry is
written right after the files, so an install that stops later can still be
removed. A shortcut that cannot be made, or a `settings.json` left alone or
not writable, does not stop the install; the last page says what was
skipped.

**Not signed.** The exe carries no code-signing certificate, so Windows
SmartScreen may say "Windows protected your PC". Choose "More info", then
"Run anyway".

**Uninstall.** Settings > Apps > Installed apps > Taser > Uninstall, or run
`uninstall.exe` in the install folder. It asks first, then whether to delete
the browsing data in `%LOCALAPPDATA%\Taser` too (the default keeps it). The
"Installed apps" entry goes last, and only once `taser.exe` is gone, so a
removal that fails halfway can be run again from there. Once the entry is
gone, `uninstall.exe` deletes itself and the install folder a moment after
it closes.

**Command line.**

| Command | Does |
| --- | --- |
| `taser-setup.exe` | the wizard |
| `taser-setup.exe --quiet [--engine=duckduckgo\|google\|bing]` | installs with no window; answers from an existing `settings.json`, else the defaults |
| `uninstall.exe [--uninstall] [--quiet] [--delete-data]` | removes Taser (never installs); `--quiet` asks nothing and keeps the data unless `--delete-data` is given |

Exit codes: 0 done, 1 cancelled, 2 unknown command line, 3 Taser is open
(uninstall), 4 something could not be removed, 5 install failed, 6 another
Setup is running.

Known limits, left as they are:

- Setup does not install the WebView2 Runtime. Windows 11 ships it; on a
  Windows 10 PC without it the wizard says so and stops.
- Per-user only: there is no install for all users of a PC.

## Requirements

- Rust (stable, edition 2024)
- Microsoft Edge WebView2 Runtime (ships with Windows 11)
- Tailwind CSS v4 standalone CLI, only when changing the UI styles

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

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+T | new tab |
| Ctrl+W | close the active tab (closing the last one quits) |
| Ctrl+Shift+T | reopen the last closed tab |
| Ctrl+Tab / Ctrl+PgDn | next tab |
| Ctrl+Shift+Tab / Ctrl+PgUp | previous tab |
| Ctrl+1 … Ctrl+8 (also numpad) | go to tab 1–8 |
| Ctrl+9 | go to the last tab |
| Ctrl+Shift+PgUp / Ctrl+Shift+PgDn | move the active tab left / right |
| Ctrl+L | focus the address bar |
| Alt+← / Alt+→ (and the Back/Forward keys) | back / forward |
| F5 / Ctrl+R / Ctrl+F5 | reload |
| Ctrl+F | find in page (WebView2's find bar; also in the menu) |
| Ctrl+P | print preview (WebView2's; also in the menu) |
| Ctrl+= / Ctrl++ / Ctrl+wheel up | zoom in |
| Ctrl+- / Ctrl+wheel down | zoom out |
| Ctrl+0 | reset zoom |
| F11 | fullscreen on/off; Esc also leaves it |
| Ctrl+H | history list |
| Ctrl+D | bookmark the page and open its editor; on a bookmarked page, open the editor with Remove focused (Ctrl+D, Enter removes it) |
| Ctrl+Shift+O | bookmark list, with a filter |
| Ctrl+J | downloads (WebView2's flyout) |
| Alt+F / Alt+E | main menu (also the strip's ⋮ button) |

In the tab strip, with a tab focused: ←/→/Home/End move focus, Enter or Space
selects it, Delete closes it, Shift+F10 or the Menu key opens its context menu.
In the address bar's suggestion list: ↑/↓
choose, Enter opens, Esc closes and restores what was typed. In the menu:
↑/↓/Home/End move, Enter picks, Esc closes.

Shortcuts are Ctrl without Alt only: AltGr (Ctrl+Alt) on e.g. Turkish layouts
always types its character.

**Pinned tabs.** A tab's context menu (right-click, or Shift+F10 / the Menu
key on a focused tab) has "Pin tab" (or "Unpin tab") and "Close tab"; the main menu's "Pin tab" does the same
for the active tab. There is no shortcut for it. Pinned tabs sit first in the
strip, narrow, showing the page icon only; the title is the tooltip and the
accessible name, which ends in "(Sabitlendi)". A pinned tab has no close button
and Ctrl+W, middle-click, Delete and the close command leave it open: unpin it
first. Moving a tab (Ctrl+Shift+PgUp/PgDn or dragging) keeps it inside its
group, pinned or not, and new tabs open after the pinned ones.

## Checks

```sh
cargo build
cargo clippy --workspace --all-targets
cargo clippy --workspace --all-targets --features selftest
cargo test --workspace
```

`--workspace` takes Setup along. Setup's unit tests write and remove a key of
their own under `HKCU\Software` and a shortcut under `%TEMP%`. GitHub
Actions (`.github/workflows/ci.yml`) runs the same lint and tests on Windows
for every push, and fails when `THIRD-PARTY-NOTICES.txt` is out of date:
after a dependency change, run `python -X utf8 build/make_notices.py`.

### Releasing

1. Set the version in `Cargo.toml` and `installer/Cargo.toml`, and add a
   `## [x.y.z] - date` section to `CHANGELOG.md`.
2. Run the checks above and the in-app self-test (below), and go through the
   current `docs/v0.*-manual-checklist.md` on a Windows PC.
3. Tag and push: `git tag vx.y.z && git push origin vx.y.z`.
   `.github/workflows/release.yml` checks the tag against `Cargo.toml`,
   builds Taser and then Setup around it on a clean runner, and makes a
   **draft** release with `taser-setup.exe`, `SHA256SUMS.txt`,
   `THIRD-PARTY-NOTICES.txt` and that CHANGELOG section.
4. Try the draft's `taser-setup.exe`, then press "Publish release".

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
Needs network access (example.com, duckduckgo.com).

```sh
XB_SELFTEST_DIR=selftest-out cargo run --release --features selftest
# last line of selftest.log: DONE failures=0 checks=<n>
```

The self-test keeps its saved session and window place in
`<XB_SELFTEST_DIR>\profile` (emptied at the start of each run), never in the
real `%LOCALAPPDATA%\Taser`, and its single-instance names follow that
folder, so it runs alongside a normal Taser.

A run passes only with `failures=0`. `n` is the number of PASS lines; if it
differs from `EXPECTED_CHECKS` in `src/selftest.rs` (a check was skipped, e.g.
a script callback never came back), an `all-expected-checks-ran` FAIL is
logged first. Update the constant when adding or removing checks.

The self-test build never reaches the Chrome Web Store: its store and update
service are a fake that answers from a table (`webstore::fake`), and it accepts
packages signed only by their own developer key (`crx::Policy::SelfSigned`),
so it can install and update test extensions. That makes it unsafe as a
browser: **a `--features selftest` build is for testing only and is never
distributed.** A normal build has neither the fake nor that policy.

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

## Fullscreen

F11 and a page's own fullscreen (a video, `requestFullscreen`) hide the strip.
Every entry shows a notice over the top centre for 3.5 s: the site's host (from
the tab's URL, not from the page) and the way out. Known trade-offs:

- For those 3.5 s the notice band (600x40 at the top centre) takes clicks
  there instead of the page.
- Esc in fullscreen belongs to the app: it leaves fullscreen (either kind) and
  does not reach the page, so a page cannot use Esc for itself while
  fullscreen.
- Leaving a page's fullscreen asks the page to call `document.exitFullscreen()`
  in its own world, which its script can ignore. The window is restored
  regardless; a page that stays in element fullscreen then only fills its own
  area below the strip.
- Keyboard Lock (`navigator.keyboard.lock()`) has no browser switch of its
  own. A script removes it from every content frame before the page's scripts
  run (best effort, like any script in the page's world), and
  `--disable-features=SystemKeyboardLock` keeps system keys (Alt+Tab, the
  Windows key) out of its reach.

## Session, window and single instance

The open tabs (order, active tab, titles, zoom, pinned) and the window's size,
position and maximized state come back on the next start. F11 fullscreen does
not: the window reopens as it was before F11. Tab history (Back/Forward) is
not kept either. Only the active tab loads at start; the others show their
saved titles and load when first selected. Closing the last tab quits and
keeps that tab for the next start. While "Clear browsing data on exit" clears history, the tabs are not kept at all (see "Clearing at
quit").

Saved when the app closes and about 1.5 s after any change (in the
background), so after a crash the last saved state comes back. A window whose
saved place is on a screen that is no longer there opens on a visible one.

The files are listed under "Data files" below. Each file carries `"v": 1` and is written as a temporary file, flushed, then
renamed over the old one. The first save of a run first copies the previous
good file to `<name>.bak` (best effort; a failed save is retried by the next
one). A file that cannot be read is moved to
`<name>.corrupt` and the `.bak` is used instead, else the defaults. A file
from a newer version is read but never overwritten. What is read back is
treated as untrusted: only `http`/`https` URLs up to 8 KiB, titles cut to 512
characters, zoom 25–500 %, and at most 500 tabs (the rest are dropped).

Only one Taser runs per profile. Starting it again, with or without an
address, hands the address (web URLs and search text only) to the running
window, which opens it in a new tab and comes to the front; the second process
then exits. It hands over only to a window whose process is the same
`taser.exe`, run by the same user at no lower integrity level; the
instance lock is open to the current user only, and not at all to that user's
lower-integrity processes. If the lock exists but was not made by Taser
(another owner, or an integrity label below Medium) or cannot be opened at
all, and no Taser window turns up, Taser starts anyway rather than not
at all. A normal (Medium) lock is always taken as genuine, so an elevated
start never runs beside a normal one; and a lock that cannot be opened while
a Taser window exists (an elevated one, met by a normal start) ends in
the "already running" message, never in a second copy. A window whose process
Taser cannot inspect counts only when Windows refuses to deliver messages
to it, which proves it runs at a higher integrity level.

Taser is not meant to run elevated (as administrator): the `.tmp`/`.bak`
writes above rely on `%LOCALAPPDATA%` being writable by the current user only.

## History, suggestions and clearing data

Every page that finishes loading is recorded in `history.jsonl` (same folder
as above): one `{"u": address, "t": title, "ts": unix seconds}` line per
visit, appended in the background at most every 2 s and when the app closes.
Only `http`/`https` addresses up to 8 KiB are kept, titles cut to 512
characters; the browser's own pages never are. The file is read as untrusted:
bad or torn lines are skipped (and dropped at the next rewrite), and at most
its last 16 MiB are read. Past 50,000 visits it is compacted to the newest
40,000, written to a temporary file and renamed over the old one.

Typing in the address bar lists up to 8 matching pages under it, by address or
title; addresses that start with the text, and pages visited often and
recently, come first. Only visits the user started count as "often": typed or
picked addresses and link clicks (as WebView2 reports them); a page's own
script navigations only refresh "recently". ↑/↓ choose one (its address goes into the box), Enter
opens it, Esc closes the list and restores what was typed. The list never
takes focus from the address bar, and closes when focus or the window moves,
the window is resized, the tab changes or a page starts loading (a jump to a
`#fragment` within the same page does not close it).

Ctrl+H opens the history list (one row per address, newest first, with a
search box). × then "Delete?" removes every visit to that address; "Delete
all history" removes all history. "Clear browsing data" removes history plus
WebView2's cookies and all site data (local storage, IndexedDB, cache
storage, service workers…), its disk cache and its own browsing history.
Saved passwords, autofill and the download list are kept. Both also forget
the recently closed tabs (Ctrl+Shift+T), and both ask for confirmation first.

**Clearing at quit.** "Clear browsing data on exit" in the settings
(off by default) clears, each time Taser quits, the kinds ticked under it
(all three when the switch is turned on): "History and open tabs" (history,
the recently closed tabs, the open tabs saved for the next start and
WebView2's own browsing history), "Cookies and site data" (cookies and all
site data, as above; sites sign you out) and "Cache" (the disk cache).
Extensions with their own storage and on/off state, bookmarks, settings, saved
passwords, autofill and the download list are kept. The clear runs after the
window is hidden and waits at most about 5 s for each part (the history file,
then WebView2); what does not finish in time is logged to stderr and cleared
at the next start.

While the switch is on, `exit-clear.json` says what a quit would still owe.
A start that finds it owing something (Taser crashed, was ended from Task
Manager or the power went) clears those kinds before any tab loads, again
waiting at most about 5 s for each part; what still does not finish is tried
again at quit. A clean quit leaves it owing nothing.

With "History and open tabs" ticked, the open tabs are not saved: "On startup: Open the last session" then opens one blank tab (or the address Taser was started
with), as there is no last session to open; the window's place is still kept.
"Open a blank tab" and "Open the home page" are unchanged, and so is every start with
history left unticked.

## Bookmark import and export

The bookmark list (Ctrl+Shift+O) has "Import…" and "Export…" at its
foot. Both use the system's Open and Save dialogs, shown by Rust on a thread
of its own, so no path or file content ever reaches the UI page: only a short
result code and counts come back, shown under the list ("3 bookmarks added, 1 skipped.").

- **Export** writes every bookmark as one flat list in the Netscape bookmark
  HTML format that Chrome, Edge and Firefox import. Titles and addresses are
  HTML-escaped; the file is written atomically (tmp → rename).
- **Import** reads such a file (Chrome, Edge and Firefox exports included) as
  untrusted input (`src/bookmarks_html.rs`): at most 8 MiB, 50,000 links and
  32 folder levels are read, folders are flattened, only `http`/`https`
  addresses are kept (user name and password removed), titles are trimmed
  and cut to the same length as the editor's. Addresses already bookmarked,
  repeats within the file and links past the 10,000-bookmark limit are
  skipped and counted. Bytes that are not UTF-8 are read as `�`.

## Data files

All in `%LOCALAPPDATA%\Taser`, next to the WebView2 profile
(`EBWebView\`). A profile made before the rename (in
`%LOCALAPPDATA%\X-Browser`) stays where it is and keeps being used. A self-test build uses `<XB_SELFTEST_DIR>\profile` instead.

| File | Contents | Written |
| --- | --- | --- |
| `session.json` | open tabs (URL, title, zoom, `"pinned": true` only on pinned ones; missing or not a boolean reads as unpinned, and pinned tabs are kept first) and the active one, at most 500 tabs | ~1.5 s after a change and at exit |
| `window.json` | normal rect (physical px), maximized | same |
| `history.jsonl` | one `{"u","t","ts"}` line per visit; past 50,000 visits compacted to 40,000; at most the last 16 MiB read | appended at most every 2 s and at exit |
| `bookmarks.json` | `{"v":1,"items":[{"url","title","added"}]}`, at most 10,000 items, file at most 4 MiB | on each change |
| `settings.json` | `engine` (duckduckgo, google, bing), `startup` (last session, one blank tab or the home page), `home` (an http/https address of at most 2,048 characters; empty: the new tab page), `autofill` (on/off), `download_dir` (empty: the system Downloads folder), `tracking` (off, basic, balanced, strict; default balanced), `https_only`, `strip_params`, `gpc` (each on/off, default on; see "Privacy"), `exit_clear` (on/off, default off) with `exit_clear_history`, `exit_clear_cookies`, `exit_clear_cache` (each on/off, default on; see "Clearing at quit"), `appearance` (system, light, dark; default system); file at most 64 KiB | on each change; Setup writes `engine`, `startup`, `appearance` and `tracking` and keeps the rest |
| `exit-clear.json` | what a quit still owes, as `history`, `cookies`, `cache` (each on/off; missing or unreadable: everything "Clear browsing data on exit" has ticked); file at most 1 KiB | when the switch or its kinds change, at start and at quit |
| `extensions.json` | extensions Taser installed (id, name, version, folder, source, on/off), at most 500, `first_run_ubol` (`pending`, `done` or `user_removed`), `last_update_check` (seconds) and `last_error` (the last install error nobody saw: id, message of at most 300 characters, time); file at most 1 MiB | on each install, removal or change |
| `extensions\<id>\<version>\` | unpacked extensions Taser owns | on install, update and removal |

The JSON files carry `"v": 1` and are written as tmp → flush → rename, with a
`.bak` of the previous good file and a `.corrupt` copy of a file that could
not be read. Everything read back is treated as untrusted (http/https only,
size and count limits; a settings value this version does not know reads as
its default). Deleting the folder resets Taser to first-start state.

A download folder must be an absolute, existing folder; the Windows Startup
folders (yours and all users', and anything below them) are refused, so a
download cannot land where Windows runs it at sign-in.

## Menu, downloads and settings

The strip's ⋮ button, Alt+F or Alt+E opens the main menu: new tab, pin or unpin the active tab, find, zoom
(−, +, reset), print, history, bookmarks, downloads, settings and "Extensions"
(see "Extensions"). Each item calls what its own shortcut calls. Downloads use
WebView2's own flyout (progress, pause/cancel, "open file", "open folder");
SmartScreen stays on. The strip's downloads button appears once the session has
had a download. Settings (search engine, startup, home page, autofill,
download folder, tracker blocking, the three privacy switches, clearing at
quit, appearance) are saved on each change and take effect at once. The page
groups them in cards under headings; on/off settings are switches, the three
kinds to clear at quit are checkboxes under their switch, and the rest radio
buttons or a text field with its own buttons.

**Buttons in the overlay pages.** One filled button marks the step that
finishes a dialog ("Done", "Add", "Update"); the button that confirms
a deletion or a removal ("Delete", "Remove" in the extension question) is
filled red. The question before opening another application fills
"Cancel" instead of "Open", so the safe answer is the one that stands out.
Everything else, including the button that starts a deletion, is
outlined.

**New tab page and home button.** A blank tab (Ctrl+T, the strip's +) shows
Taser's new tab page: a search box (it searches with the chosen engine, or
goes to what looks like an address), the eight most visited sites (one tile
per site) and the first eight bookmarks. The tab itself stays `about:blank`,
with the address bar empty and focused; the page is written into it only when
it is the app's own empty blank document, so a site's blank page never gets
it, and the tiles are letters, so drawing it loads nothing. The strip's home
button, next to reload, goes to the home address set in settings ("Home page"; it takes what the address bar would go to, as long as that is a web
address, not a search) or, with none, to the new tab page. "On startup: Open the home page" starts with it instead of the last session.

Tracker blocking is WebView2's tracking prevention for the content
profile (the tabs and their extensions, not the UI's own profile): Basic (known harmful trackers only), Balanced (the default, also trackers from
sites you have not visited), Strict (most trackers; some sites may break) or
Off, which leaves blocking to the extensions (uBlock Origin Lite) when the
two together break a site. `settings.json` stores them as basic, balanced,
strict and off.

"Appearance" picks light or dark for the whole browser: Same as Windows (the
default, follows the Windows app mode as it changes), Light or Dark. It sets
the window's own theme (its border), the strip, menus and settings, and the
colour scheme both WebView2 profiles report, so sites that support dark mode
(`prefers-color-scheme`) and Taser's new tab and error pages follow it too.
The strip and the overlay are built with a chosen theme, and each tab gets it
before its first page loads, so nothing flashes in the other theme at start.
A profile that already has the scheme is not written again. `settings.json`
stores it as system, light or dark.

## Privacy

Three switches under "Privacy" in the settings, all on by default:

- **HTTPS-only** (`https_only`): an `http://` address is tried as `https://`
  first. If that fails, the tab shows Taser's error page saying "This site does not offer a secure connection", with "Open with http anyway" (load the http
  address; the host is then let through on http until Taser closes) and
  "Try again" (try https again). Local and private hosts (`localhost`,
  loopback, private and link-local addresses, single-label names, `.local`,
  `.lan`, `.internal`, `.home.arpa`, `.test` and the like) and addresses with
  an explicit port are never upgraded.
- **Tracking parameters** (`strip_params`): known click-tracking parameters
  (`utm_*`, `fbclid`, `gclid`, `dclid`, `msclkid`, `mc_eid`, `igshid`,
  `yclid`, `_hsenc`, `_hsmsclk` and others, in `src/url_clean.rs`) are removed
  from the address before a page loads. The rest of the query, its order and
  the `#fragment` stay.
- **Global Privacy Control** (`gpc`): every request a tab makes carries
  `Sec-GPC: 1`, and pages see `navigator.globalPrivacyControl === true`.

Under "Browsing data", "Clear browsing data on exit" (off by
default) clears history, cookies and site data, and the cache at each quit,
or after a crash at the next start; see "Clearing at quit".

Known limits, left as they are:

- A rewritten load (stripped or upgraded) is started again as a plain GET: a
  form posted to an address with tracking parameters, or to http, loses its
  body. Each load is rewritten at most 4 times, so two rewrites cannot loop.
- An https page that redirects back to http on the same host is let through
  on http (the site asks for it); it is not marked as an exception.
- The http exceptions are for the run only and are not saved.
- Turning GPC off or on reaches requests at once but `navigator` only in
  documents loaded after; open pages see the change when they are reloaded.
- GPC is set with WebView2's request hook (`WebResourceRequested` on every
  request of the tab) while it is on. With the hook in place, adding or
  updating an extension cancels a page load still in flight in an open tab;
  the tab keeps its previous page until it is loaded again.
- Only top-level page loads are rewritten; frames and requests a page makes
  itself keep their addresses.

## Security indicator and external applications

The start of the address box shows the connection of the page on screen: a lock
for https, "Not secure" for http, "Certificate error" for a host whose
certificate failed in this run, and "Page crashed" with a reload button for a
crashed tab (the tab itself stays empty). Every state has its own icon or text,
never colour alone, and is read out by screen readers when it changes. After
more than 64 hosts with certificate errors in one run, no https page counts as
secure until the next start; the indicator then says "Certificates are not trusted" (told once, not in a dialog).

A click on the indicator (or Enter on it) opens the site information panel
under it, for the page's site (`scheme://host[:port]`; http and https pages
only). It names the site and its connection and lists its permissions — Location, Camera, Microphone, Notifications, Clipboard and Autoplay always, any
other kind only once the site has one set — each with "Ask" (for autoplay "Default"), "Allow" or "Block". A choice is kept in the profile at
once; some take effect when the page is loaded again. "Delete this site's data" asks first, then deletes that one site's cookies and storage (local and
session storage, IndexedDB, cache storage, service workers), leaving every
other site and the extensions' storage as they were. Tracker blocking stays
one profile-wide level (WebView2 has no per-site switch for it); uBlock Origin
Lite has its own per-site switch in its popup.

A page never starts another application by itself. A `mailto:`, `tel:` or
similar link the user clicked shows a question in the overlay (the scheme, the
asking site and the whole address). "Open" counts only after a short pause
(500 ms) since the question appeared, and anything that closes the question
(Esc, a click elsewhere, a tab switch, a navigation, 60 s) answers "no".
Every other `ms-` scheme is refused without a question.

A page that cannot load (unknown host, no connection, refused connection,
time-out, bad certificate) shows Taser's own error page, never
WebView2's Edge-branded one: a title for the kind of error, a short
explanation, the failed address as plain text and a "Try again" button.
The address bar keeps the failed address, the error page never shows the
lock, and Back and Forward step over it like any page. The page is written
only into WebView2's error document (`chrome-error://`), which no site can
load or script, and only as text. A bad certificate has no "proceed anyway".

Known limits, left as they are:

- A real certificate error has not been checked against the error page here;
  the self-test checks unreachable hosts only.
- `ms-windows-store:` is the one `ms-` scheme let through (to the same
  question), because sites link to their Store page and it only shows a page
  of the Store.
- The question appears at a random spot near the middle, so a page cannot
  place a button under "Open" beforehand. In a narrow or short window there is
  little room around the middle and the spot hardly moves; the 500 ms pause
  still holds.
- WebView2's own find bar (Ctrl+F) is a separate window: whether it follows
  the window when the window is moved has not been verified.

## Extensions (v0.3)

Content tabs can run Chrome extensions (Manifest V3; MV2 ones may stop working
on a future WebView2 runtime). They live in the content tabs' WebView2
profile only: the strip and the overlay run in a separate profile (`XbUi`)
that no extension reaches. There is no password manager: WebView2 never
offers to save passwords, whatever the autofill setting says.

**Ad blocking on first start.** uBlock Origin Lite
(`ddkjiahejlhfcafbddmgiahcphecmpfh`) installs by itself, without a question,
on the first start that has a data folder: Taser downloads it from the
Chrome Web Store a few seconds after the window is up. If that fails (no
network, say), it tries again on the next start. It is installed once: after
the user removes it, Taser never installs it again on its own (it can
still be installed by hand from the store).

**Installing from the Chrome Web Store.** On an extension's store page the
address box shows "Add" (or "Remove" when it is installed). The store's own
"Add to Chrome" and "Remove from Chrome" buttons go through the same flow.
Every install asks first, in the overlay: name, version, and its permissions
and site access in plain words, with "Add" or "Cancel". Removing asks too.
WebView2's own "Add … to Microsoft Edge?" dialog is not used. The package is
checked before anything is unpacked: it must be a CRX3 signed by the Chrome Web
Store and by the extension's own key, and its id must be the one asked for. The
signature, not the host it came from, is what makes it trusted.

**Extensions page.** The menu's "Extensions" lists each extension with its icon,
name and version, an on/off switch, "Options" (opens its options page in a
new tab; only for an extension that has one and is turned on) and "Remove"
(asks in the page first; the extension's own settings are deleted with it).
Each operation shows on its row until WebView2 answers, and turns into an
error if it does not answer within 10 s. The two extensions built into
WebView2 (the PDF viewer among them) are not listed. The page's "Chrome Web Store" link opens the store in a new tab.

An extension that got into the profile without going through Taser (Edge's
own dialog, say) is turned off at the next start and listed as "Installed outside Taser", without an icon, options or popup. It can be turned on or
removed there; turned on, it is still not recorded, so the next start turns it
off again.

**Toolbar button and popups.** While a turned-on extension has a popup
(`action.default_popup`), the strip shows a puzzle-piece button. It lists
those extensions, and a pick opens the popup under the button. The popup
stays invisible until its page has been measured, then takes the page's own
size within Chrome's limits (25 to 800 px wide, 25 to 600 px high), and follows
it while the page grows or shrinks, so it never shows at a stale size or
place. The popup stays on its extension's pages: other navigations, new windows and downloads
are refused, and it cannot start another application, not even after a
question. It closes on Esc, on its own `window.close()`, when the focus goes
elsewhere (a click outside, another window), on a tab switch and when the
window moves or is resized. Closed by Esc or `window.close()`, it gives the
keyboard back to the puzzle-piece button, as a menu button gets it back.

**Updates.** Extensions installed from the store and turned on are checked for
updates at most once a day, on their own: a timer looks every minute, and the
time of the last check is kept in `extensions.json`. A turned-off extension is
not updated. The Extensions page's "Check for updates" runs the same check
by hand (a check already running counts as it); the button stays disabled
meanwhile, and the page then says that everything is current, how many updates
were queued, that there was nothing to check, or that the check failed. A newer
version is checked like an install (signature, same id and key, and the size
and SHA-256 the update service gave) and replaces the old one in place, so the
extension keeps its settings; the old folder is deleted afterwards. It asks
only when the new version wants a permission or site the installed one did not
have, or lets sites or other extensions message it, runs its scripts in more
frames, replaces a browser page or changes its manifest version ("Update" or "Cancel", listing only what is new). An update of an extension the Extensions page is still switching or removing waits for the next check. It asks only when nothing
else is on screen or only the Extensions page is: an update found with the page
open (by its button or by the daily check) asks over the page, and the page
comes back once the question is answered or closed ("Cancel" keeps the
installed version); if the install fails after "Update", the page says why
under the extension's row. With another overlay
page open (a menu, a question), an extension's popup open, in fullscreen or
with Taser in the background it waits for the next check. Otherwise it goes
in without a question. A version whose download
or install failed is not fetched again until the next start.

An install or update that fails with no question of its own on screen (its
question already gone, or an update that never asked), so nobody saw why, is
kept as the last error in `extensions.json`. The Extensions page shows it once,
under its extension's row (or on a line at the top if the extension is gone),
and then clears it.

Clearing browsing data leaves extensions and their settings alone.

**Network.** Installs and update checks are plain HTTPS GETs over WinHTTP
(`src/net.rs`), from a worker thread:

- The first request always goes to the Google update service,
  `https://clients2.google.com/service/update2/crx`, with the extension's id
  and the WebView2 runtime version (`prodversion`). For an install it asks for
  a redirect to the package; for an update check, for an XML answer listing
  each installed store extension's id and version.
- The package itself comes from wherever that answer points: the install's
  redirect, or the update answer's `codebase`. In practice that is
  `clients2.googleusercontent.com` (seen in the v0.3 spike), but the code does
  not pin the host. It accepts any public DNS name over HTTPS: at most 5
  redirects, each `Location` checked by hand; no `http`, IP addresses,
  single-label names or user names in URLs; TLS 1.2 or later.
- No cookies, no stored credentials and no automatic sign-in are sent. The
  User-Agent is `Taser` and nothing else. The system proxy settings are
  used.

The store page itself is an ordinary page in a content tab, like any other
site.

**Licence and credit.** uBlock Origin Lite is by Raymond Hill and
contributors, under GPLv3 ([source](https://github.com/uBlockOrigin/uBOL-home)).
Taser (MIT) does not ship it, copy it or change it: it downloads the
publisher's own package from the Chrome Web Store at run time. See
`docs/v0.3-licensing.md` (not legal advice).

Extensions live in `%LOCALAPPDATA%\Taser\extensions\<id>\<version>`
(uBlock Origin Lite takes about 47 MB once WebView2 has indexed its rules),
recorded in `extensions.json` (see "Data files"). Nothing is deleted under
`extensions` if that folder is itself a junction or link.

Known limits, open until checked by hand (`docs/v0.3-manual-checklist.md`):

- Optional permissions an extension asks for at run time: whether a question
  appears, and whose.
- Whether WebView2 accepts a newer version of an installed id from the store
  (an update in place worked with a local test extension).
- After `extensions.json` and its `.bak` are both lost, whether uBlock Origin
  Lite stays turned off (unknown to the record) and whether the first-run
  install runs again. The "removed by the user" choice is lost in that case,
  and also when an older v0.3 build without that field rewrites the file, or
  the main file is damaged and the `.bak` predates the removal.
- The popup matches the active tab by URL; two tabs on the same URL can
  confuse an extension's per-tab view. `tabs.getCurrent`,
  `windows.getCurrent` and `lastFocusedWindow` are not covered.
- The store button hook relies on the store's private browser contract
  (`chrome.webstorePrivate`). If Google changes it, the strip's "Add" still
  works; the store's own button may then open Edge's dialog, and an extension
  added that way shows up turned off with an unknown source.
- Removing an extension when `extensions` is a junction: nothing is deleted
  through it; what the page shows is not verified yet.

## Icon

`assets/taser.ico` (16, 24, 32, 48 and 256 px) is drawn by
`assets/make_icon.py` (pure Python, deterministic; run it after changing the
design). `build.rs` embeds it in the exe as icon resource 1 without any build
dependency, and the window and taskbar icons load that same resource.

The README's banner, timing chart and architecture picture (`docs/media/*.svg`,
light and dark) are drawn the same way by `docs/media/make_media.py`.

## Layout

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/architecture-dark.svg">
  <img alt="One tao window holding the UI strip webview, one webview per content tab and an overlay webview, all driven by the Rust core over IPC" src="docs/media/architecture-light.svg" width="100%">
</picture>

| Path | Purpose |
| --- | --- |
| `src/main.rs` | window, event loop |
| `src/app.rs` | owns all state; webview creation, layout, IPC handling |
| `src/tabs.rs` | pure tab model (order, active tab, placement, JSON) |
| `src/url.rs` | address bar input → URL or search; scheme blocking |
| `src/url_clean.rs` | tracking-parameter removal and the https form of an http address (pure) |
| `src/privacy.rs` | HTTPS-only, tracking-parameter and GPC switches; per-tab load rewrites and http exceptions |
| `src/commands.rs` | closed IPC command and shortcut sets |
| `src/strip.rs` | tab strip extras: reorder, reopen closed tab, Ctrl+1..9, mute, pin, the tab context menu |
| `src/page_tools.rs` | page zoom (keys, indicator) and fullscreen (F11, the page's own) |
| `src/native/mod.rs` | WebView2 features wry does not expose (keys, crashes, window) |
| `src/native/content.rs` | content-tab hooks: URL, history, loading, popups |
| `src/native/favicon.rs` | tab favicons as checked, size-capped PNG `data:` URLs |
| `src/native/audio.rs` | per-tab "playing sound" state and muting |
| `src/native/zoom.rs` | per-tab zoom factor: Ctrl+wheel on, change events, set/read |
| `src/native/fullscreen.rs` | a page's element fullscreen (video, `requestFullscreen`) events |
| `src/native/download.rs` | downloads through WebView2's own flyout; SmartScreen left on |
| `src/native/policy.rs` | content-tab policy hooks: certificate errors, external launches stopped, navigation outcome |
| `src/native/error_page.rs` | writes Taser's error page into a tab whose load failed |
| `src/native/privacy.rs` | Global Privacy Control in a tab: the `Sec-GPC` request hook and the `navigator` script |
| `src/native/tools.rs` | settings- and menu-driven WebView2 calls: autofill, download folder, tracking prevention, Find, Print |
| `src/native/dialog.rs` | the system's Open and Save file dialogs (bookmark import and export), on a thread of their own |
| `src/history.rs` | history file: append, bounded read, compaction, ranking, delete, clear data |
| `src/exit_clear.rs` | clearing browsing data at quit, and at the next start after a crash (`exit-clear.json`) |
| `src/overlay.rs` | third child webview for popups (suggestions, history, bookmarks, menu, settings, site information, launch and store questions, Extensions); placement and closing |
| `src/bookmarks.rs` | bookmarks file (re-checked on load, read off the UI thread), star state, Ctrl+D editor, Ctrl+Shift+O list with import and export, bookmarks as a suggestion source |
| `src/bookmarks_html.rs` | the Netscape bookmark HTML file: a capped parser for imports, the writer for exports |
| `src/menu.rs` | main menu (⋮, Alt+F, Alt+E): items call what their shortcuts call |
| `src/downloads.rs` | counts downloads (strip button) and opens/closes the flyout (Ctrl+J) |
| `src/settings.rs` | `settings.json`: engine, startup, home page, autofill, download folder (with its checks), tracking prevention, privacy switches |
| `src/newtab.rs` | the new tab page written into blank tabs: search box, most visited sites, bookmarks |
| `src/error_page.rs` | error status → error page text, and the script that shows it |
| `src/policy.rs` | security indicator, certificate-error memory, external-launch question |
| `src/site_info.rs`, `src/native/site.rs` | the site information panel: a site's permissions (read, set) and deleting its data |
| `src/extensions.rs` | `extensions.json`, install/remove/enable, start-up reconcile with WebView2's list |
| `src/native/extensions.rs` | WebView2's extension calls (add, list, enable, remove) on the content profile |
| `src/ext_ui.rs` | the Extensions page and the strip's extensions button; which `chrome-extension://` pages a tab may load |
| `src/popup.rs`, `src/native/popup.rs` | an extension's popup: its webview, placement, what closes it, what it may not do |
| `src/webstore.rs` | Web Store install, removal and update jobs, the question, the daily check |
| `src/firstrun.rs` | first-run uBlock Origin Lite: state, one install, never again after removal |
| `src/cws.rs` | Chrome Web Store: detail-page ids, download and update-check URLs, update answers, permission text |
| `src/net.rs` | HTTPS GET over WinHTTP: redirects checked by hand, size and time limits |
| `src/crx.rs` | CRX3 signature check and safe unpacking |
| `src/ui.rs` | embedded UI assets, custom protocol, CSP |
| `src/store.rs` | versioned JSON files: atomic writes, `.bak`, corrupt-file recovery |
| `src/session.rs` | what is saved (tabs, window place), when, and restoring it |
| `src/instance.rs` | single instance: mutex, hand-over to the running window |
| `src/timing.rs` | opt-in startup milestones (`XB_TIMING`) |
| `src/selftest.rs` | in-app scenario test (`--features selftest` only) |
| `ui/` | UI strip (HTML, vanilla JS, Tailwind source + build) |
| `ui/overlay.html`, `ui/js/overlay.js` | overlay page: suggestion rows, history list, launch question |
| `ui/js/suggest.js` | address-bar side of suggestions (keys, selection, restore) |
| `ui/js/bookmarks.js` | the star (UI page), the editor and list with its import/export result line (overlay page); keeps no state |
| `ui/js/menu.js`, `ui/js/settings.js` | menu and settings pages in the overlay; draw and report only |
| `ui/js/security.js` | draws the connection indicator Rust decides; its button opens the site panel |
| `ui/js/site.js` | the site information panel (overlay); draws and reports only |
| `ui/js/extensions.js`, `ui/js/ext-button.js` | Extensions page and the extensions button's list (overlay), the button (strip) |
| `ui/js/extask.js`, `ui/js/webstore.js` | the store question (overlay) and the address box's "Add"/"Remove" button |
| `docs/` | v0.2 and v0.3 design notes, manual test checklists, v0.3 licensing note |
| `assets/` | app icon and the script that draws it |
| `build.rs`, `build/res.rs` | embeds the icon, the version (Properties > Details) and, for Setup, its manifest in the exe |
| `build/make_notices.py`, `build/licenses/` | writes `THIRD-PARTY-NOTICES.txt` from `Cargo.lock`; licence texts two crates do not carry |
| `THIRD-PARTY-NOTICES.txt` | licences of every crate built into the exes (generated) |
| `CHANGELOG.md`, `SECURITY.md` | what each release changed; how to report a security problem |
| `.github/workflows/` | `ci.yml` lint and tests on Windows; `release.yml` a draft release for a `v*` tag |
| `installer/src/` | Setup: `main.rs` command line and dispatch, `wizard.rs` window and webview, `page.rs` the wizard's pages and commands, `choices.rs` the answers and the `settings.json` merge, `install.rs` files, shortcuts and registry, `uninstall.rs`, `system.rs` Win32 calls, `paths.rs`, `cli.rs` |
| `installer/ui/` | the wizard page (`setup.html`, `setup.js`); styled by `ui/dist/app.css` |
| `installer/build.rs` | packs the compressed `taser.exe` and notices, the logo and the version into Setup |

Profile data lives in `%LOCALAPPDATA%\Taser`.
