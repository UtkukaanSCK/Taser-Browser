# Changelog

What each release of Taser changed. The release workflow copies a
version's section into its GitHub release.

## [Unreleased]

### Fixed

- `taser.exe` and `taser-setup.exe` carry the C runtime inside them. Before,
  they needed `VCRUNTIME140.dll` from the Visual C++ Redistributable, which
  a clean Windows does not have, and Windows does not start an exe whose
  DLL is missing. `taser.exe` is 119,808 bytes larger.

### Security

- The uninstaller starts `cmd.exe` and `PING.EXE` from the Windows system
  folder by their full path when it deletes itself, not by a bare name
  that Windows looks up elsewhere first.

## [0.3.0] - 2026-12-03

The first public release, installed with `taser-setup.exe`.

### Added

- **Setup.** One download, no administrator rights. Before installing it
  asks for the search engine (DuckDuckGo, Google or Bing), what opens at
  startup, the appearance, tracker blocking, shortcuts, and whether Taser is
  listed among Windows' browsers. Running a newer Setup updates in place
  and keeps bookmarks, history, sessions and extensions.
- **Uninstall** from Settings > Apps > Installed apps; browsing data is kept
  unless you ask for it to be deleted.
- **Chrome extensions** (Manifest V3) from the Chrome Web Store, each
  package's signature checked before it is unpacked; uBlock Origin Lite on
  the first start, never again once removed.
- **Site information panel**: each permission of a site, and one button to
  delete its data.
- `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` next to `taser.exe`, and
  version details in each exe's Properties.

### Changed

- The whole interface is in English.

### Known limits

- The exe is not code-signed: Windows SmartScreen may warn on the first
  run ("More info", then "Run anyway").
- Windows only; the WebView2 Runtime must be present (Windows 11 has it).
- Taser does not check for its own updates yet: watch the releases page.
