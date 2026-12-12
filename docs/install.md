# Installing Taser

Download `taser-setup.exe` from the
[releases page](https://github.com/UtkukaanSCK/Taser-Browser/releases) and run
it. It needs no administrator rights: Taser goes to
`%LOCALAPPDATA%\Programs\Taser` for the current Windows user only, with
`LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` next to it. Each release lists
the file's SHA-256 in `SHA256SUMS.txt`; `certutil -hashfile
taser-setup.exe SHA256` prints the same value for an untouched download.
From 0.3.1 on, the release workflow also signs a provenance attestation for
`taser-setup.exe` and for the `taser.exe` inside it; `gh attestation verify
<file> --repo UtkukaanSCK/Taser-Browser` checks either one, the installed
`taser.exe` included.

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

Running a newer `taser-setup.exe` updates Taser in place; Taser's own
"Update to Taser x.y.z" menu row downloads it, checks it and starts it
(see ["Updating"](features.md#menu-downloads-and-settings)). The questions start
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

**DLLs.** Setup takes the Windows DLLs it loads from System32 only: it is
linked with `/DEPENDENTLOADFLAG:0x800` and calls `SetDefaultDllDirectories`
first thing. A DLL that a page dropped into the Downloads folder next to
`taser-setup.exe` is not loaded in place of a Windows one.

**Uninstall.** Settings > Apps > Installed apps > Taser > Uninstall, or run
`uninstall.exe` in the install folder. It asks first, then whether to delete
the browsing data in `%LOCALAPPDATA%\Taser` too (the default keeps it). The
"Installed apps" entry goes last, and only once `taser.exe` is gone, so a
removal that fails halfway can be run again from there. Once the entry is
gone, `uninstall.exe` deletes itself and the install folder a moment after
it closes.

**Language.** Setup is in English or Turkish. When a Taser profile exists
(an update, an uninstall), it uses the language chosen in Taser's settings;
for a first install, or with "Same as Windows", it uses the Windows display
language: Turkish when Windows is shown in Turkish, English otherwise. It
only reads Taser's `settings.json` for this, never writes it. The
shortcut's tooltip and the descriptions it writes into Windows are in that
language; uninstall removes them whatever language wrote them.

**Command line.**

| Command | Does |
| --- | --- |
| `taser-setup.exe` | the wizard |
| `taser-setup.exe --quiet [--engine=duckduckgo\|google\|bing]` | installs with no window; answers from an existing `settings.json`, else the defaults |
| `uninstall.exe [--uninstall] [--quiet] [--delete-data]` | removes Taser (never installs); `--quiet` asks nothing and keeps the data unless `--delete-data` is given |

Exit codes: 0 done, 1 cancelled, 2 unknown command line, 3 Taser is open
(uninstall), 4 something could not be removed, 5 install failed or no
WebView2 Runtime (wizard), 6 another Setup is running.

Known limits, left as they are:

- Setup does not install the WebView2 Runtime. Windows 11 ships it. On a
  PC without it (or with one that does not work) the wizard says so before
  its window opens, offers to open Microsoft's download (the Evergreen
  Bootstrapper, about 2 MB, signed by Microsoft) in the browser (or shows
  the link to copy if Windows cannot open it), and stops with exit code 5;
  run the download, then Setup again. Setup itself
  downloads and runs nothing. `--quiet` does not look for the runtime.
  Why: [v0.4-design.md](v0.4-design.md#webview2-runtime-on-pcs-without-it-33).
- Per-user only: there is no install for all users of a PC.
