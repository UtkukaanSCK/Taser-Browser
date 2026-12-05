# Changelog

What each release of Taser changed. The release workflow copies a
version's section into its GitHub release.

## [Unreleased]

### Added

- Taser writes its log to `taser.log` in its profile folder
  (`%LOCALAPPDATA%\Taser`) as well as to stderr, one line per event with
  the time in UTC. At 512 KiB the file is renamed to `taser.old.log`, so
  the two together stay near 1 MiB. The log is never uploaded.
- The log keeps out what you browse: addresses become `<url>` and your
  user folder `%USERPROFILE%`, and no page title, typed text, bookmark or
  history entry is logged, including from a profile file that cannot be
  read.
- A panic (how Rust stops on an error in Taser, or in a library it uses,
  that the code cannot go on from) leaves its place in the code and its
  message in `taser.log` before Taser ends, and the bug report form asks
  for that file. The file copy of every line, the panic line included, is
  hidden as above, and the string a slicing error quotes becomes `<text>`;
  stderr shows the panic as Rust prints it. A panic message can be any
  other text: read the file before attaching it. A stack overflow, running
  out of memory or a fault in native code ends Taser with no line about
  it. The log names extensions by their ID (when one is installed, when an
  install or removal fails, or when Taser turns one off because it did not
  install it), so it can show which ones are installed.

## [0.3.1] - 2026-12-05

### Added

- Each release carries a signed provenance attestation for
  `taser-setup.exe` and `taser.exe`: `gh attestation verify taser-setup.exe
  --repo UtkukaanSCK/Taser-Browser` checks that a download was built by this
  repository's release workflow. The build job can no longer write to the
  repository; only the job that uploads the draft can.

### Fixed

- `taser.exe` and `taser-setup.exe` carry the C runtime inside them. Before,
  they needed `VCRUNTIME140.dll` from the Visual C++ Redistributable, which
  a clean Windows does not have, and Windows does not start an exe whose
  DLL is missing. `taser.exe` is 119,808 bytes larger.
- A host name too long to show reads `invalid-name.invalid`, the last
  Turkish text left in the interface (it was `gecersiz-ad.invalid`).

### Changed

- `url` 2.5.9 and `cookie` 0.18.3, for RUSTSEC-2026-0592 and
  RUSTSEC-2026-0594. Neither reached Taser: it never calls
  `Url::origin()`, and does not use private cookies or `fork`.

### Security

- The uninstaller starts `cmd.exe` and `PING.EXE` from the Windows system
  folder by their full path when it deletes itself, not by a bare name
  that Windows looks up elsewhere first.
- Setup loads the Windows DLLs it needs from System32 only. Before, a
  file named like one of them (`dwmapi.dll`, `VCRUNTIME140.dll`, ...) in
  the Downloads folder next to `taser-setup.exe` was loaded in its place.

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
