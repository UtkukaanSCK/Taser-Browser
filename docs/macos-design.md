# A macOS build (#81)

Written 2026-12-13 on master `35b4e24`, from the code, wry 0.57.4's source,
GitHub's pages, the probe on a Mac described in #81, and one CI job on
`macos-latest` (below). The question: what would a macOS build of Taser on
WKWebView take, and should it leave "Not planned"?

Short answers:
- **It does not compile on macOS today: 54 errors, 41 of them WinHTTP in
  `src/net.rs`.** The rest are in five files. `src/native/` already has a
  `#[cfg(not(windows))]` stand-in in every file, and wry and tao build for
  the Apple target with the same graph except the Windows and Apple crates.
- **Most of `src/native/` has a WKWebView counterpart, but much of it is
  outside wry.** wry's navigation delegate has no load-failure or
  certificate method, and with no permission handler wry grants camera and
  microphone. Three things cannot be done on WKWebView: web
  notifications, a tracking prevention level, and the `Sec-GPC` header.
- **CI can build and test it, free:** `macos-latest` is macOS 26 on Apple
  silicon, free for a public repository. But CI cannot be the Mac for the
  rest. The self-test drives WebView2, and nobody on the project has a Mac
  for the manual checklist.
- **Recommendation: do #82 now and stop there until someone can run Taser
  on a Mac.** #82 is the compile gating and a macOS CI job, which keeps the
  shared code portable at little cost. The window, menu and feature stages
  (#83 to #89) wait for a person with a Mac. No macOS build is released
  before #85 (the safety floor).

## What builds on macOS today

### The CI probe

A throwaway workflow on the investigation branch ran on `macos-latest`
(run 49131072187, 2026-12-13). The image was `macos-26-arm64` 20261207.0551,
with macOS 26.7.3, arm64, 3 CPUs, 7 GiB and Xcode 26.6. The toolchain was
`rust-toolchain.toml`'s 1.100.1, host `aarch64-apple-darwin`. The job is
not merged.

| Command | Result |
| --- | --- |
| `cargo tree -p taser --target aarch64-apple-darwin -e normal` | 102 lines against 104 for x64 Windows. Only on macOS: `objc2` 0.6.5, `objc2-app-kit`, `objc2-foundation`, `objc2-web-kit` and `objc2-core-foundation` 0.3.2, `block2`, `dispatch2`, `core-foundation`, `core-graphics`, `dirs` 7.0.0 and their helpers. Only on Windows: `webview2-com` 0.39.1, `windows` 0.62.2 and its parts, `parking_lot`, `dunce`, `syn`. |
| `cargo check --locked -p taser` | 54 errors, 6 warnings |
| `cargo check --locked -p taser --all-targets` | 58 errors, 8 warnings |

Errors by file (`cargo check -p taser`; `--all-targets` adds 3 in
`src/update/download.rs`'s tests and 1 in `src/crx/testpkg.rs`):

| File | Errors | Why |
| --- | --- | --- |
| `src/net.rs` | 41 | WinHTTP calls and constants, used without a gate |
| `src/update/download.rs` | 8 | `windows::` paths, and `OpenOptionsExt::share_mode` and `MetadataExt::file_attributes` (Windows' `std::os::windows`) for holding the downloaded Setup |
| `src/log.rs` | 2 | `GetShortPathNameW`, for hiding the user folder's 8.3 form |
| `src/crx.rs` | 1 | CNG for SHA-256 and the package signatures |
| `src/ui.rs` | 1 | `BROWSER_ARGS` is defined for Windows only, but used on both |
| `src/overlay.rs` | 1 | a borrow error in the `cfg(not(windows))` branch only: `ui::build_overlay(&app.win().window, &mut app.context, ...)` borrows `app` twice. The Windows branch borrows the two fields apart (`app.wins.current()`). The stand-in path went out of step when multiple windows landed, and nothing compiles it. |

The 6 warnings are unused imports in the stand-ins (`error_page`,
`favicon`, `fullscreen`, two in `native/mod.rs`, and `holds_flyout` in
`downloads.rs`).

The whole job took 62 s, from start to end, with the toolchain install
and two `cargo check` runs that stopped at the errors. The time for a
build, clippy and the tests that pass is not known until it compiles.

### The probe on a Mac (#81)

From the issue, on macOS 26, Apple silicon, master `4aacad7`. It was not
repeated here.
- About 100 lines in seven files took `cargo check` from 53 errors to 0.
- A window opened with the strip, and a tab loaded example.com. The
  session came back on restart. The release build was 2.0 MB.
- Clicks and keys could not be sent, so the address bar, new tab, back
  and forward, find and zoom were not tried.
- The stand-ins are no-ops. Navigation policy, HTTPS-only, error pages,
  permissions, downloads, find and extensions did nothing. A second start
  opened a second Taser (`src/instance.rs`).
- WebKit saved a download to `~/Downloads` with no prompt and nothing in
  Taser.

## What in `src/native/` is WebView2-only

Every file has a WebView2 implementation (`#[cfg(windows)]`) and a
stand-in (`#[cfg(not(windows))]`). The table pairs each with what
WKWebView offers.

The WKWebView column comes from Apple's API names and wry 0.57.4's source
(`src/wkwebview/`); none of it was built or tried here. Three kinds of
answer:
- **wry**: wry 0.57.4 already exposes it.
- **delegate**: it needs Taser's own `objc2` code, beside or around wry's
  delegates.
- **none**: WKWebView has no public API for it.

| `src/native/` | WebView2 today | WKWebView | Kind |
| --- | --- | --- | --- |
| `content.rs` | navigation start and end, address and history changes, the page-input probes, `harden_content` (settings that turn off browser features) | `decidePolicyForNavigationAction` (wry's `with_navigation_handler`), `didCommit` and `didFinish` (wry), the address through KVO on `URL` | wry, partly delegate |
| `mod.rs` | `attach_accelerators` | the menu bar's key equivalents (#84). No WebView2-style key hook in a page. | delegate |
| `mod.rs` | `attach_process_failed` | `webViewWebContentProcessDidTerminate` (wry implements it) | wry |
| `mod.rs` | `clear_browsing_data`, `clear_browsing_data_of` | `WKWebsiteDataStore` `removeDataOfTypes`, for all or per site | delegate |
| `mod.rs` | `ui_language`, `is_elevated` | `NSLocale.preferredLanguages`. No elevation on macOS. | delegate |
| `mod.rs` | `capture_png` (self-test) | `takeSnapshot` | delegate |
| `error_page.rs` | Taser's page for a failed load, by `WebErrorStatus` | `didFailProvisionalNavigation`. wry's delegate does not implement it, and a certificate error shows a blank page (#85). Needs a delegate wrapped around wry's, and `didReceiveAuthenticationChallenge` for certificates. | delegate |
| `policy.rs` | `LaunchingExternalUriScheme` and Taser's question, `ShellExecuteW` | a non-web scheme in `decidePolicyForNavigationAction`, then Taser's question and `NSWorkspace openURL` | wry + delegate |
| `privacy.rs` | `apply_gpc` (the `Sec-GPC` header through `WebResourceRequested`) | no header injection for navigations. Only `navigator.globalPrivacyControl`, through a user script. | none (header) |
| `tools.rs` | `set_tracking` (tracking prevention level) | WebKit's own prevention is always on, with no level | none |
| `tools.rs` | `find` | `findString:withConfiguration:` (macOS 13): found or not found, no count. Taser's own find bar. | delegate |
| `tools.rs` | `print` | wry `print_with_options` | wry |
| `tools.rs` | `download_folder`, `set_download_folder` | `WKDownload`'s `decideDestinationUsingResponse` (wry's download started handler can change the path) | wry |
| `tools.rs` | `apply_content_settings`, `color_scheme` | `WKPreferences`, and the window's `NSAppearance` | delegate |
| `download.rs` | WebView2's operation (progress, pause, resume, cancel), the flyout, Taser's list | `WKDownload` (macOS 11.3): `NSProgress` for progress, `cancel` with resume data, and `resumeDownloadFromResumeData`. No pause, and no download panel of WebKit's own, so Taser's list is the only UI. wry gives start and end only. | delegate |
| `favicon.rs` | `FaviconChanged`, `GetFavicon` | no public favicon API. The page's `<link rel=icon>`, read by script and fetched by Taser. | delegate |
| `fullscreen.rs` | `ContainsFullScreenElementChanged` | `fullscreenState` (macOS 13) through KVO | delegate |
| `zoom.rs` | `ZoomFactor` | `pageZoom` (macOS 11) | delegate |
| `audio.rs` | `IsDocumentPlayingAudio`, `IsMuted` | `requestMediaPlaybackState` and `pauseAllMediaPlayback` (macOS 12). A tab can be paused but not muted, and "playing" has to be asked for. | partly none |
| `site.rs` | per-site permissions, clearing a site's data | wry's `with_permission_handler` (Allow, Deny, or Default for WebKit's own prompt). It gets the kind, not the origin, so a per-site store needs Taser's own UI delegate. Data per site through `WKWebsiteDataStore`. | wry + delegate |
| `site.rs` | notifications | WKWebView does not offer the Notification API | none |
| `dialog.rs` | `IFileDialog` (bookmark import, export, download folder) | `NSOpenPanel`, `NSSavePanel` (in `objc2-app-kit`, already in the graph) | delegate |
| `extensions.rs`, `popup.rs` | WebView2's browser extensions, extension popups | `WKWebExtension` (macOS 15.4). The tab and window protocols are Taser's to implement, and the Chrome Web Store build of uBlock Origin Lite asks for permissions WebKit does not list (#89). | delegate, maybe none |
| none | SmartScreen (WebView2's reputation check) | `WKPreferences.fraudulentWebsiteWarningEnabled`, for addresses. No download reputation. | partly |

Outside `src/native/`, these shared modules use Windows directly:
- `src/net.rs` (WinHTTP) and `src/crx.rs` (CNG) need the system's own on
  macOS (#86).
- `src/update/download.rs` holds the Setup through Windows sharing modes.
  On macOS the updater only tells the user (#86).
- `src/instance.rs` is the single instance (#88). `src/log.rs`, `src/ui.rs`
  and `src/main.rs` have small Windows-only parts.
- `installer/` (Setup) stays Windows-only.

wry 0.57.4 also has `with_data_store_identifier` (a separate store per
profile, macOS 14), which the strip's own store needs (#85). Its macOS
proxy option needs macOS 14 too.

## What CI would cost

From GitHub's pages, read 2026-12-13:
- `macos-latest` is a standard runner: Apple silicon (M1), 3 CPUs, 7 GB of
  memory, a 14 GB SSD. It maps to the `macos-26-arm64` image, as the probe
  saw. Intel runners have their own labels (`macos-15-intel`,
  `macos-26-intel`). [runners][ghrun]
- "Use of the standard GitHub-hosted runners is free and unlimited on
  public repositories." Taser's repository is public. [runners][ghrun]
- At most 5 macOS jobs run at once on the Free plan (20 jobs in all), and
  larger runners share that limit. [limits][ghlimits]
- A private repository would pay $0.062 a minute for macOS, against $0.010
  for Windows and $0.006 for 2-core Linux. [billing][ghbill]

So one macOS job per pull request and push costs nothing in money. In
time, its length is unknown until the code compiles (see "The CI probe").
It runs beside the Windows jobs, so it adds to a pull request's wait only
when it is the longest job.

CI cannot cover the rest on a Mac:
- The self-test (`--features selftest`) drives WebView2 through
  `src/native/`, and its fake Web Store and test hosts are Windows code
  (SChannel). A macOS self-test would be a port of its own.
- The manual checklist needs a person at a Mac. Without one, every stage
  after #82 ships code that nobody has clicked.

## What issues 82 to 89 each need

| Issue | What it needs | Size | Mac needed? |
| --- | --- | --- | --- |
| #82 Build on macOS and check it in CI | gate the Windows-only code above (net, crx, update download, log, ui, and the overlay borrow), make the tests compile, remove the dead-code warnings for `-D warnings`, and add a macOS job (fmt, clippy, test for `-p taser`). Add the Apple target to `deny.toml` and `build/make_notices.py`. | small to medium | no: CI is enough |
| #83 A Mac window | tao's title bar options (transparent, full-size content, traffic light inset), hide the strip's own window buttons on macOS, dragging, the system font, Dock reopen | medium | yes: it is about look and feel, and tao's button placement is a known risk |
| #84 A menu bar and Cmd shortcuts | the `muda` crate on macOS only, an Edit menu so copy and paste work, Cmd shortcuts, saving the session inside `LoopDestroyed` | medium | yes |
| #85 The safety floor | navigation policy and HTTPS-only, an error page through a delegate around wry's, a separate store for the strip, a camera and microphone prompt (`with_permission_handler` returning Default), no download without the user seeing it | medium to large | yes: each item needs a test or a checklist line on a Mac |
| #86 An HTTPS client and package checks | `NSURLSession` in `net.rs` behind the same limits, Security or CommonCrypto in `crx.rs`, and an updater that only tells the user | medium | partly: unit tests run in CI, a real update check needs a Mac |
| #87 Page tools | downloads (`WKDownload` and Taser's list), find, zoom, full screen, favicons, clearing data, site permissions, audio. One pull request per group. | large | yes |
| #88 One Taser per profile, a bundle and a release | single instance, a script for `Taser.app` (Info.plist, `.icns`, ad-hoc signing, zip), a `build-macos` release job, and the README's first-launch steps for an app that is not notarised | medium | yes: the first-launch path must be tried |
| #89 Extensions | an investigation of `WKWebExtension` (macOS 15.4+), or a built-in `WKContentRuleList` blocker instead | investigation | yes |

## Recommendation

1. **Do #82 now.** It changes nothing for Windows users. It catches the
   kind of drift the probe found (the overlay's stand-in branch broke
   unnoticed when multiple windows landed), and CI can check it fully. Its
   macOS job is the one to merge, with `-D warnings` like the Windows
   ones, not the throwaway job of this investigation.
2. **Move macOS from "Not planned" to "Later", staged and gated:** the
   stages are #82 to #89 in that order. #83 to #89 start only when someone
   on the project can run Taser on a Mac and keep a macOS manual
   checklist. CI is not enough for a browser that nobody has clicked.
3. **Order after #82:** #85 (the safety floor) and #86 (the HTTPS client)
   first, because they decide whether a Mac build is safe. Then #83 and #84
   (the window and the menu, so it can be used). Then #87 (page tools),
   then #88 (the release, as a beta, Apple silicon only, macOS 14 or later).
   #89 last, with a content-rule blocker as the fallback.
4. **Say what will not come**, in the docs of the first macOS release: web
   notifications, the tracking prevention level and the `Sec-GPC` header.
5. **Linux stays "Not planned".** #81 asked about macOS only.

## Not verified

- Anything of WKWebView in Taser: no Mac was used here. The table's
  WKWebView column comes from API names and wry's source, not from runs.
- How long a macOS job takes once the code compiles, with clippy and the
  tests.
- The issue's probe results (seven files, the 2.0 MB build) are quoted from
  #81, not repeated.
- Whether `with_permission_handler`'s Default gives WebKit's own camera
  prompt in a window that is not Safari.

[ghrun]: https://docs.github.com/en/actions/reference/runners/github-hosted-runners
[ghlimits]: https://docs.github.com/en/actions/reference/limits
[ghbill]: https://docs.github.com/en/billing/concepts/product-billing/github-actions
