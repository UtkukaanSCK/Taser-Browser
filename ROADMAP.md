# Roadmap

This page says what Taser is working towards and why, from the 0.3.0 release onwards.
Each theme names an outcome first; the tasks under it are candidates, not promises.
To propose a change, open an issue and say which outcome it serves.

Last reviewed: 2 Jan 2027

## Principles

- Light and small: one executable on the system WebView2, built with `wry` + `tao` only.
- Private by default: no telemetry, no accounts, and nothing sent that the user did not start.
- Keyboard first: every common action has a shortcut.
- The pages under `docs/` are the spec: a change in behaviour changes them in the same pull request.
- Non-commercial: no paid tier, no sponsorship, no donations.

## 0.3.x (released)

Patch releases. About eight small pull requests, so the work fits next to school.

### Users can trust the file they download

**Outcome:** a user can check that `taser-setup.exe` was built from this repository by its release workflow, and the release job cannot be misused by the build steps it runs.

**We will know when:**
- `gh attestation verify taser-setup.exe --repo UtkukaanSCK/Taser-Browser` passes for the next release, and the README says how to run it.
- In `release.yml`, only the job that publishes the draft has `contents: write`, and no build step runs inside it.
- The link in `SECURITY.md` opens a working private report form.

**Candidate work:**
- [x] In one pull request: split `release.yml` into a build job (`contents: read`, `persist-credentials: false`) and a release job that only uploads, and add `actions/attest-build-provenance` for `taser-setup.exe` and `taser.exe`.
- [x] Turn on private vulnerability reporting in the repository settings (a setting, not a pull request).
- [x] Start `cmd` by its full system path in `installer/src/uninstall.rs`.
- [x] Check Setup's imports with `dumpbin /imports` for DLL search-order planting from the Downloads folder; if it applies, link with `/DEPENDENTLOADFLAG:0x800` and call `SetDefaultDllDirectories`.

### A broken change fails on the pull request

**Outcome:** a pull request shows whether the release build and Setup still build, and whether the code is formatted, before anyone merges it.

**We will know when:**
- Every pull request has a green or red check for the release build of Taser and Setup, with `taser-setup.exe` attached as a workflow artifact.
- CI fails on unformatted Rust, on line-ending changes, and on a `ui/dist/app.css` that does not match `ui/input.css`.

**Candidate work:**
- [x] Build `cargo build --release` and Setup in `ci.yml` on every pull request, as the release workflow does.
- [x] Add `.gitattributes` with fixed line endings, run `cargo fmt` once, then add `cargo fmt --check` to CI. Merge this when few other pull requests are open, since it touches many lines.
- [x] Rebuild `ui/dist/app.css` in CI and fail on a diff, like the existing `THIRD-PARTY-NOTICES.txt` check.

### The docs match the browser

**Outcome:** a new user or contributor reads docs that agree with the code and can see what Taser looks like.

**We will know when:**
- The binary size in the README and the timing table in `docs/development.md` agree with each other and with the released exe.
- No file in the repository still calls the project "X-Browser".
- `src/webstore.rs` and `src/overlay.rs` contain no Turkish strings.
- The README shows at least one screenshot of the real window.

**Candidate work:**
- [x] Fix the docs drift above in one pull request: the 1.84 MB size in the README against 1,656,832 B in the timing table, the old project name wherever it remains, the two Turkish strings.
- [x] Add light and dark screenshots of the main window, with tabs and the overlay open.
- [x] Create a label set (`security`, `good first issue`, `roadmap`, with GitHub's `documentation` for docs, next to the existing `bug` and `enhancement`) and open one issue per unchecked task on this page (#12 to #36).

## 0.4 (released as 0.4.0)

### Users hear about a new version without watching GitHub

**Outcome:** a user on an old version learns that a newer one exists and can install it in one step.

**We will know when:**
- With an older version installed, Taser says that a newer release exists within a day of it being published.
- The check can be turned off in Settings, and `docs/privacy-and-security.md` names the one request it makes.

**Candidate work:**
- [x] Ask the GitHub releases API for the latest tag at most once a day, with a setting to turn it off.
- [x] Show the new version and its CHANGELOG section; "Update" downloads `taser-setup.exe` and runs it, since Setup already updates in place.
- [x] Check the download's SHA-256 against `SHA256SUMS.txt` before running it.
- [x] Check a signature made outside CI, or the provenance attestation, before running the download (to investigate).

### Tabs, overlay and extension install are tested on every pull request

**Outcome:** a change that breaks tabs, the overlay or installing an extension fails on the pull request, not on the founder's PC during release prep.

**We will know when:**
- CI runs a self-test suite on a Windows runner for every pull request, and it passes three runs in a row on `master`.
- That suite makes no request to a live host.

**Candidate work:**
- [x] Replace fixed sleeps in `src/selftest.rs` with waits on the event the step expects.
- [x] Map test hosts to a local server with `--host-resolver-rules`, as the v0.3 design spike did.
- [x] Split the self-test into suites (tabs, overlay, extensions, settings) so CI can run the fast ones.
- [x] Find out whether a hosted Windows runner can show the WebView2 windows the self-test needs (to investigate).

### A crash leaves something to attach to a bug report

**Outcome:** after a crash, a user can find a local log and attach it to an issue. Nothing is uploaded.

**We will know when:**
- A forced panic in a release build leaves a log file in the profile folder with the panic message.
- The bug report template asks for that file and says where it is.

**Candidate work:**
- [x] Write log lines to a size-capped file in `%LOCALAPPDATA%\Taser` as well as stderr.
- [x] Add a panic hook that writes the message and location before `panic = "abort"` ends the process.
- [x] Keep URLs and page titles out of the log by default.

### Builds and dependencies are checked, not trusted

**Outcome:** a known-vulnerable or wrongly licensed dependency, or a toolchain change, fails CI instead of reaching a release.

**We will know when:**
- `cargo deny check` runs in CI for advisories, licences and sources.
- `rust-toolchain.toml` pins the toolchain, and a CI job builds with the `rust-version` in `Cargo.toml`.
- Dependabot opens grouped weekly pull requests for Cargo and GitHub Actions.

**Candidate work:**
- [x] Add `deny.toml` and a `cargo-deny` step.
- [x] Add `rust-toolchain.toml` and an MSRV job.
- [x] Add `.github/dependabot.yml` for `cargo` and `github-actions`, grouped and weekly so it does not flood the queue.

## 0.5 (released as 0.5.0)

The unticked tasks below did not make 0.5.0 and stay open for a later release.

### More people can use Taser

**Outcome:** Turkish speakers and screen reader users can use Taser without help. Turkish comes first because the founder speaks it and can check every string.

**We will know when:**
- Every item in the accessibility part of the manual checklist is ticked, with Narrator.
- With Turkish chosen, no English text is left in the strip, overlay, Settings or Setup.

**Candidate work:**
- [ ] Go through the manual checklist with Narrator and fix what fails.
- [x] Move UI strings into one table per language; English stays the default. This changes the "everything is English" rule for UI text only.
- [x] Give Setup (its wizard page and messages) its own string tables; the browser's are done.
- [x] Add Turkish (#27): a language setting, Same as Windows by default.
- [x] Give Setup a Turkish table: it follows Taser's language setting, else the Windows display language.

### Everyday browsing gaps close

**Outcome:** users stop switching to another browser for the common jobs Taser does only partly today.

**We will know when:**
- An imported bookmark file keeps its folders.
- A user can open a private window and search open tabs from the keyboard.

**Candidate work:**
- [x] Keep bookmark folders on import and export.
- [x] Show bookmark folders: make, rename, delete and choose them.
- [x] Private window: a profile that is never written to disk (to investigate with WebView2's in-private mode).
- [x] Build multiple windows in four stages, the first after PRs #78 (Turkish) and #76 (downloads) merge: see `docs/v0.5-design.md`. The fourth stage is the private window.
- [x] Build the private window (#29), after multiple windows (#36): Ctrl+Shift+N and the menu open a window whose tabs are in memory only; see `docs/v0.5-design.md`, "Status" of the private window.
- [ ] Test what the private window's "Not verified" list names (crash dumps, shader caches, `chrome.storage`, WebView2's download list), and decide on "Allow in private windows" for extensions: see `docs/privacy-and-security.md`.
- [x] Tab search from the address bar.
- [x] A downloads list of Taser's own, beyond the WebView2 flyout (to investigate).
- [x] Probe a downloaded `.exe` and a file SmartScreen flags with the flyout hidden, before the list is built: WebView2 does wait for a decision the list cannot give, for an unknown or flagged `.exe`, `.msi` or `.dll`, and no API shows the verdict (`docs/v0.5-design.md`, "A downloads list of Taser's own (#31)", "Probe 3").
- [x] Build the downloads list in the overlay (#31): the flyout stays shown (`Handled` false) for program, installer, library and script types; the list joins a download's retries, and a closed tab's downloads show as not followed (`docs/v0.5-design.md`, "Status" of the downloads list).

## 0.6 (released as 0.6.0)

### Many tabs and several accounts stay in order

**Outcome:** users can keep many tabs, and two accounts of one site, open without losing track of them.

**Candidate work:**
- [x] Tab groups, and tabs in a column on the left.
- [x] Containers: tabs with their own cookies and sign-ins.
- [x] A list of recently closed tabs, and a question before several tabs are closed.
- [x] Put unused tabs to sleep.
- [x] A reader view, picture in picture and page screenshots.
- [x] Bookmark folders, a search engine of your own, and saving passwords through WebView2 (off by default).
- [ ] Go through `docs/v0.6-manual-checklist.md` on a Windows PC.

## 0.7 (0.7.0)

### Taser looks and works the way its user wants

**Outcome:** users can move over from another browser, make Taser their own, and work with several pages at once.

**Candidate work:**
- [x] Bring bookmarks, history and extensions over from Chrome, Edge or Brave.
- [x] Wallpapers, theme colors, corner shapes, a compact density and a new tab page of your own.
- [x] A bookmarks bar, toolbar buttons and keyboard shortcuts that can be changed.
- [x] Split view and workspaces.
- [x] Taser identifies as itself to sites, not as Microsoft Edge.
- [x] Give back the memory of long-asleep tabs, and free a page that stops responding.
- [ ] Go through `docs/v0.7-manual-checklist.md` on a Windows PC.

## Later

Ordered by how many users a theme reaches, how sure we are it is wanted, and how much work it takes for one developer.

### Later: Wider reach and safer native code

**Outcome:** Taser installs on more Windows PCs without a warning, and its unsafe code is explained and tested.

**We will know when:**
- SmartScreen does not warn on a fresh download.
- Every non-test `unsafe` block in `src/native/` has a SAFETY comment, and each file there has tests.

**Candidate work:**
- [x] Apply for free OSS code signing, for example SignPath Foundation (to investigate): `docs/signing.md`.
- [ ] Sign releases through SignPath Foundation: apply, then add the signing jobs to `release.yml` (`docs/signing.md`).
- [ ] Check the owner's P-256 signature before running an update's download (`docs/v0.4-design.md`); needs the owner's offline key pair.
- [x] Offer Microsoft's WebView2 bootstrapper on Windows 10 PCs without the runtime (to investigate).
- [x] A Windows on ARM build (to investigate).
- [x] Build and ship Windows on ARM in three steps (build settings, an ARM64 self-test job, the second Setup and its update): see `docs/v0.5-design.md`. It ships in 0.5.0 as a beta, not yet tried on an ARM PC.
- [x] SAFETY comments and tests for `src/native/`.
- [x] Multiple windows (to investigate).

### Later: Taser on a Mac

**Outcome:** Taser runs on a Mac and feels like a Mac app, and nothing changes for Windows users.

**We will know when:**
- A macOS job in CI builds and tests the shared code on every pull request.
- Someone on a Mac has gone through a macOS manual checklist before the first macOS release, which is a beta.

**Candidate work** (in this order; the plan and what each needs are in `docs/macos-design.md`). Only #82 starts now: the others wait until someone on the project can run Taser on a Mac.
- [x] A macOS build on WKWebView (to investigate, #81).
- [x] Build on macOS and check it in CI (#82).
- [ ] The safety floor on macOS (#85): blocks any macOS release.
- [ ] An HTTPS client and package checks on macOS (#86).
- [ ] A Mac window: traffic lights, dragging and the Dock (#83).
- [ ] A menu bar and Cmd shortcuts (#84).
- [ ] Page tools on macOS (#87).
- [ ] One Taser per profile, an app bundle and a macOS release (#88).
- [ ] Extensions on macOS (to investigate, #89).

## Not planned

- A bundled Chromium or any engine other than the system WebView.
- Telemetry, analytics or crash upload.
- Accounts or sync.
- A password manager of Taser's own: a list, import, export or sync of passwords. Offering to save them through WebView2 is a setting, off by default (decided 24 Dec 2026).
- DevTools in release builds: they would expose the UI webview's IPC.
- Linux builds for now: the crate is Windows-only, and only macOS was looked into (`docs/macos-design.md`).
- A paid tier, sponsorship or donations.

## How this roadmap changes

- Anyone can propose a change with a feature request that says which outcome it serves.
- The roadmap is reviewed at each minor release, and "Last reviewed" changes then.
- A task is ticked when its pull request merges; a theme leaves the page when its "We will know when" checks pass.
