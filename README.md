<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/banner-dark.svg">
  <img alt="Taser: a light, minimal desktop browser in Rust on WebView2" src="docs/media/banner-light.svg" width="100%">
</picture>

# Taser: a lightweight, open source web browser for Windows

Written in Rust on the system WebView (WebView2), with tabs in a column or
along the top, tab groups, containers, a reader view, tracking protection and
Chrome extensions.

**[Download for Windows](https://github.com/UtkukaanSCK/Taser-Browser/releases/latest/download/taser-setup.exe)**
(Intel or AMD) ·
[for ARM](https://github.com/UtkukaanSCK/Taser-Browser/releases/latest/download/taser-setup-arm64.exe)

[![CI](https://github.com/UtkukaanSCK/Taser-Browser/actions/workflows/ci.yml/badge.svg)](https://github.com/UtkukaanSCK/Taser-Browser/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/UtkukaanSCK/Taser-Browser)](https://github.com/UtkukaanSCK/Taser-Browser/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-52525b)](LICENSE)

[Install](#install) · [Build](#build-from-source) · [Shortcuts](#keyboard-shortcuts) · [Documentation](#documentation) · [Contributing](#contributing) · [Security](#security)

</div>

**Status:** early. Version 0.7.0 is the latest release; 0.3.0 was the first
public one. Taser runs on Windows only, and `taser-setup.exe` is not
code-signed, so Windows SmartScreen may warn before it runs.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/screenshot-dark.png">
  <img alt="Taser's window with three tabs (Example Domain, duckduckgo.com and the active New tab), the new tab page with its search box and most visited sites, and the main menu open at the right" src="docs/media/screenshot-light.png" width="100%">
</picture>

## Highlights

<table>
<tr>
<td width="33%" valign="top">

### 🗂️ Tabs in order
Vertical tabs in a column on the left, or along the top. Named, coloured tab
groups fold away, and tabs left unused go to sleep. Split view shows two tabs
side by side, and workspaces keep sets of tabs apart.
</td>
<td width="33%" valign="top">

### 👥 Two accounts at once
A container has its own cookies and sign-ins, so the same site can be open in
Personal and in Work, signed in to both.
</td>
<td width="33%" valign="top">

### 📖 Just the article
A reader view shows a page's text alone. Picture in picture and full-page
screenshots are in the menu.
</td>
</tr>
<tr>
<td width="33%" valign="top">

### ⚡ Small and quick
One 1.85 MB executable (0.3.0), two crates for the window and the webview, no
framework. The window is usable about 350 ms after the process starts.
</td>
<td width="33%" valign="top">

### 🛡️ Private by default
HTTPS-only, tracking parameters stripped before a page loads, Global Privacy
Control, and WebView2's tracking prevention on "Balanced".
</td>
<td width="33%" valign="top">

### 🧩 Chrome extensions
Manifest V3 extensions from the Chrome Web Store, each package's signature
checked before it is unpacked. uBlock Origin Lite comes on the first start,
unless you say no in Setup.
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
  <img alt="Start-up to ui-ready, measured 2026-12-04: v0.1 299 ms, v0.2 332 ms, v0.3.0 349 ms; binary 0.68, 1.26 and 1.85 MB" src="docs/media/timing-light.svg" width="100%">
</picture>

## Install

Download the Setup for your PC from the
[releases page](https://github.com/UtkukaanSCK/Taser-Browser/releases) and run
it. It needs no administrator rights: Taser goes to
`%LOCALAPPDATA%\Programs\Taser` for the current Windows user only.

| Your PC | Download |
| --- | --- |
| Intel or AMD (x64), most PCs | `taser-setup.exe` |
| ARM (Snapdragon and other Windows on ARM PCs) | `taser-setup-arm64.exe`, from 0.5.0 on |

Settings > System > About shows which one under "System type": "x64-based
processor" or "ARM-based processor". The ARM64 build has passed the
self-test in CI but has not been tried on an ARM PC yet.

Each release lists the SHA-256 of each Setup in `SHA256SUMS.txt`. This
command prints the same value for an untouched download (with
`taser-setup-arm64.exe` for the ARM one):

```bat
certutil -hashfile taser-setup.exe SHA256
```

From 0.3.1 on, each release also carries a signed record of where the file
was built. With the [GitHub CLI](https://cli.github.com/), this command
checks that a Setup came from this repository's release workflow:

```bat
gh attestation verify taser-setup.exe --repo UtkukaanSCK/Taser-Browser
```

**Not signed.** The exe carries no code-signing certificate, so Windows
SmartScreen may say "Windows protected your PC". Choose "More info", then
"Run anyway".

Setup asks for the search engine, what opens at startup, the appearance,
tracker blocking and shortcuts. Running a newer Setup updates
Taser in place. Remove it from Settings > Apps > Installed apps. Setup's
questions, updates, uninstalling and command line are in
[docs/install.md](docs/install.md).

## Requirements

- Windows with the Microsoft Edge WebView2 Runtime (ships with Windows 11;
  Setup offers Microsoft's download where it is missing)

To build from source, also:

- Rust (edition 2024; `rust-toolchain.toml` names the release the project
  builds with, and `Cargo.toml` asks for 1.90 or later)
- Tailwind CSS v4 standalone CLI, only when changing the UI styles

## Build from source

```sh
cargo run                               # debug
cargo build --release                   # target/release/taser.exe
cargo build --release -p taser-setup    # target/release/taser-setup.exe, carries the taser.exe above
```

The checks CI runs, the self-tests, the stylesheet build and releasing are in
[docs/development.md](docs/development.md).

## Keyboard shortcuts

These are the keys Taser comes with. The keys of Taser's own actions can be
changed or turned off in Settings, under "Keyboard shortcuts", and tooltips
and menus then show the new ones. Find (Ctrl+F) and print (Ctrl+P) are
WebView2's (their keys can be given to another action); Esc, Enter with Ctrl
or Alt, Shift+F10, the Menu key and the mouse combinations cannot be changed.

| Keys | Action |
| --- | --- |
| Ctrl+T | new tab |
| Ctrl+N | new window |
| Ctrl+Shift+N | new private window (also in the menu): its pages leave no history and no session, and its cookies and site data go when the last private window closes |
| Ctrl+Shift+Q | exit: quit with every window open (the next start brings them all back) |
| Ctrl+W | close the active tab (closing the last tab of a window closes the window, and the last window quits) |
| Ctrl+Shift+T | reopen the last closed tab |
| Ctrl+Tab / Ctrl+PgDn | next tab, skipping collapsed tab groups (Ctrl+Tab: the tab used last, with that setting on) |
| Ctrl+Shift+Tab / Ctrl+PgUp | previous tab (Ctrl+Shift+Tab: the other way through the order of use, with that setting on) |
| Ctrl+1 … Ctrl+8 (also numpad) | go to tab 1–8 |
| Ctrl+9 | go to the last tab |
| Ctrl+Shift+PgUp / Ctrl+Shift+PgDn | move the active tab left / right |
| (none until you choose keys) | split view: a new tab beside this one, or the two apart |
| (none until you choose keys) | go to the other side of split view |
| (none until you choose keys) | next workspace |
| (none until you choose keys) | previous workspace |
| Ctrl+L / Alt+D / F6 | focus the address bar |
| Ctrl+K / Ctrl+E | search: the address bar with "? ", and what you type after it is searched for, even if it looks like an address |
| Alt+Enter (in the address bar) | open the address or search in a new tab |
| Ctrl+click or middle click (on a suggestion or a visited page in the history list) | open it in a new tab behind this one |
| Alt+← / Alt+→ (and the Back/Forward keys) | back / forward |
| Shift+F10 / Menu key (on the Back or Forward button) | list the pages on that side |
| F5 / Ctrl+R | reload |
| Ctrl+F5 / Ctrl+Shift+R | reload without the cache |
| Ctrl+Shift+Delete | the privacy settings, where browsing data is cleared |
| Ctrl+F | find in page (WebView2's find bar; also in the menu) |
| Ctrl+P | print preview (WebView2's; also in the menu) |
| Ctrl+Shift+U | reader view: the page's article as plain text, and back (also in the menu) |
| Ctrl+Shift+Y | picture in picture on/off for the page's video (also in the menu) |
| Ctrl+Shift+S | save a picture of the visible part of the page to the download folder (also in the menu) |
| Ctrl+= / Ctrl++ / Ctrl+wheel up | zoom in |
| Ctrl+- / Ctrl+wheel down | zoom out |
| Ctrl+0 | reset zoom to the default zoom (a setting) |
| F11 | fullscreen on/off; Esc also leaves it |
| Ctrl+H | history list |
| Ctrl+D | bookmark the page and open its editor; on a bookmarked page, open the editor with Remove focused (Ctrl+D, Enter removes it) |
| Ctrl+Shift+O | bookmark list, with folders and a filter |
| Ctrl+Shift+B | show or hide the bookmarks bar |
| Ctrl+J | downloads list (Ctrl+J again closes it) |
| Alt+F / Alt+E | main menu (also the strip's ⋮ button) |

No shortcut is Ctrl+Alt, neither as Taser comes nor as you change it: that is
AltGr on e.g. Turkish layouts, and it always types its character. Changing
shortcuts, the keys in the tab strip, the suggestion list and the menu, pinned
tabs and tab groups are described in
[docs/features.md](docs/features.md#keyboard-shortcuts).

## Documentation

The pages under [docs/](docs/README.md) are the spec: they say exactly what
Taser does.

- [Installing](docs/install.md): Setup, updating, uninstalling, command line
- [Features](docs/features.md): fullscreen, session and window, history and
  suggestions, clearing data, bookmarks, data files, menu and settings
- [Privacy and security](docs/privacy-and-security.md): HTTPS-only, tracking
  parameters, Global Privacy Control, the security indicator, external
  applications
- [Extensions](docs/extensions.md): Chrome Web Store extensions, updates,
  network use
- [Development](docs/development.md): build, checks, releasing, self-tests,
  startup timing, file layout
- [Changelog](CHANGELOG.md): what each release changed

## Roadmap

What is planned next is in [ROADMAP.md](ROADMAP.md).

## Contributing

Bug reports, ideas and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md)
lists the checks a change must pass and how pull requests into `master` work.

## Security

Please report security problems privately, not in a public issue. See
[SECURITY.md](SECURITY.md).

## Maintainers

- Utku Kaan Saçak ([@UtkukaanSCK](https://github.com/UtkukaanSCK)), founder and lead developer
- Yusufhan Sacak ([@JosephDoUrden](https://github.com/JosephDoUrden)), maintainer

## Licence

Taser is under the [MIT licence](LICENSE). `THIRD-PARTY-NOTICES.txt` lists
the licences of every crate built into the exes; Setup installs it and
`LICENSE.txt` next to `taser.exe`.

## Acknowledgements

- [wry](https://github.com/tauri-apps/wry) and
  [tao](https://github.com/tauri-apps/tao) host the window and the webviews.
- Pages render in the Microsoft Edge
  [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) Runtime.
- uBlock Origin Lite is by Raymond Hill and contributors, under GPLv3
  ([source](https://github.com/uBlockOrigin/uBOL-home)). Taser does not ship
  it: it downloads the publisher's own package from the Chrome Web Store at
  run time. See [docs/extensions.md](docs/extensions.md).
