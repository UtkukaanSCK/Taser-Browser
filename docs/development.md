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
dependency update that needs a newer Rust fails there. The in-app self-test
runs in a workflow of its own, `selftest.yml` ("The self-test on a hosted
runner" below).

Every `unsafe` block in `src/native/` has a `// SAFETY:` comment saying
why it is sound, and every `unsafe fn` a `# Safety` section; the module
denies `clippy::undocumented_unsafe_blocks`, `clippy::missing_safety_doc`
and `clippy::unnecessary_safety_comment`, so clippy fails without them (a
private `unsafe fn` keeps its section by hand). The facts most of them rest on (the UI
thread, owned interfaces, out parameters, handlers) are named once at the
top of `src/native/mod.rs`. What runs without a webview has unit tests
there; the WebView2 calls are the in-app self-test's.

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
   `.github/workflows/release.yml` runs two jobs. `build` checks the tag
   against `Cargo.toml`, runs the tests and builds Taser and then Setup
   around it on a clean Windows runner, with read access to the repository
   only. `release` runs none of the repository's code: it signs a
   provenance attestation for `taser-setup.exe` and `taser.exe`, and makes
   a **draft** release with `taser-setup.exe`, `SHA256SUMS.txt`,
   `THIRD-PARTY-NOTICES.txt` and that CHANGELOG section.
4. Try the draft's `taser-setup.exe`, check it with `gh attestation verify
   taser-setup.exe --repo UtkukaanSCK/Taser-Browser`, then press "Publish
   release".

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
```

The self-test keeps its saved session and window place in
`<XB_SELFTEST_DIR>\profile` (emptied at the start of each run), never in the
real `%LOCALAPPDATA%\Taser`, and its single-instance names follow that
folder, so it runs alongside a normal Taser.

With `XB_SELFTEST_PANIC=1` as well, a self-test build panics on purpose
right after the log starts, before any window: its line must appear in
`<XB_SELFTEST_DIR>\profile\taser.log` (see `docs/v0.4-manual-checklist.md`
"Logs").

Each step has a wait before it (`DELAYS`), and some have a gate as well
(`gate` in `src/selftest.rs`): a condition on the app or a script's answer
in a view that must hold before the step runs. The clock thread asks again
every 150 ms until it does, and runs the step anyway after 25 s (30 s
for a script that never answers) so the check reports what it saw. Steps
whose first check reads state that changes by itself (a resize reaching
the strip, a page loading, a server being asked) get a gate; the other
steps still use their fixed wait.

A run passes only with `failures=0`. `n` is the number of PASS lines; if it
differs from `EXPECTED_CHECKS` in `src/selftest.rs` (a check was skipped, e.g.
a script callback never came back), an `all-expected-checks-ran` FAIL is
logged first. Update the constant when adding or removing checks.

The self-test build never reaches the Chrome Web Store, nor GitHub (Taser's
own daily check never asks, and its update fails as a network failure at
once): its store and update
service are a fake that answers from a table (`webstore::fake`), and it accepts
packages signed only by their own developer key (`crx::Policy::SelfSigned`),
so it can install and update test extensions. That makes it unsafe as a
browser: **a `--features selftest` build is for testing only and is never
distributed.** A normal build has neither the fake nor that policy.

#### Test hosts

The steps open real names: example.com, example.org, example.net,
duckduckgo.com, www.google.com, www.bing.com, httpbin.org and
www.msftconnecttest.com. A self-test build maps them, inside the browser, to
servers of its own process (`src/testhosts.rs`), so no step's page comes from
a live host. This is Chromium's `--host-resolver-rules`, as the v0.3 design
spike used it (`docs/v0.3-design.md`), with `--ignore-certificate-errors-spki-list`
beside it. `ui::build` adds both to the WebView2 environment's arguments in a
self-test build only; the release build's arguments are `ui::BROWSER_ARGS`
alone. The UI webview creates the one environment that content tabs, the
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
and removed at the end of the run (step 377), by a failed start and by a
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
presence was shown to decide it. The timing group was read from the values
in the log (the UI still 1200 px wide two seconds after the resize, the
test server not yet asked, the popup page not yet filled in), not proven;
the server that took one connection at a time is the cause that fits the
server-side ones, and it is not shown for the strip's resize and the click
on a tab. In the first three runs of the job (the same commit) no gate had
to wait: the state was there when the step was asked.

**The job.** `.github/workflows/selftest.yml` is a workflow of its own, not a
job in `ci.yml`: it runs on pushes to `master`, on pull requests and by
hand, takes about 12 minutes, and keeps a slow or failing run away from the
"CI" checks. On `windows-latest` it installs the toolchain `rust-toolchain.toml`
names, registers the `mailto` handler, builds with `--features selftest`,
runs `taser.exe` with `XB_SELFTEST_DIR` set and a 20 minute limit, and
fails unless the last line of `selftest.log` ends `DONE failures=0
checks=<EXPECTED_CHECKS>`. `selftest.log`, the screenshots and Taser's own
`taser.log` are kept for 7 days as the run's `selftest-<run id>-<attempt>`
artifact, and the failing lines are in the run's summary. The build took
1 min 53 s to 2 min 43 s, the run 9 min 31 s to 9 min 35 s (the log's last
line at +564 to +568 s), the whole job 11 min 55 s to 12 min 43 s.

**Not required yet.** The job is not among the required checks. It becomes
one after three green runs in a row on `master`, the roadmap's bar; a
maintainer then adds it to the ruleset. Until then a red run is a reason to
read its log, not to block a merge. Mapping the test hosts to a local server ("Test hosts" above) was not needed
for a hosted runner to work (the network was fine); it was done for the
roadmap's "no request to a live host". Splitting the self-test into suites
stays for a faster run.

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

## Icon

`assets/taser.ico` (16, 24, 32, 48 and 256 px) is drawn by
`assets/make_icon.py` (pure Python, deterministic; run it after changing the
design). `build.rs` embeds it in the exe as icon resource 1 without any build
dependency, and the window and taskbar icons load that same resource.

The README's banner and timing chart, and the architecture picture under
"Layout" below (`docs/media/*.svg`, light and dark), are drawn the same way by
`docs/media/make_media.py`.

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

## Layout

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="media/architecture-dark.svg">
  <img alt="One tao window holding the UI strip webview, one webview per content tab and an overlay webview, all driven by the Rust core over IPC" src="media/architecture-light.svg" width="100%">
</picture>

| Path | Purpose |
| --- | --- |
| `src/main.rs` | window, event loop |
| `src/log.rs` | the `log!` macro: stderr and the size-capped `taser.log` in the profile folder; hides addresses and the user folder |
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
| `src/overlay.rs` | third child webview for popups (suggestions, history, bookmarks, menu, settings, site information, launch and store questions, Extensions, the update page); placement and closing |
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
| `src/update.rs` | the daily check for a newer Taser: `update.json`, GitHub's latest release, versions |
| `src/update/page.rs` | the update page, the menu's update row and the menu button's dot; asking again, downloading, holding or starting Setup |
| `src/update/download.rs` | a newer Setup: download, `SHA256SUMS.txt` check, the `update\` folder, a held-open checked file, starting it |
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
| `src/testhosts.rs`, `src/testhosts/tls.rs` | the self-test's test hosts: the browser arguments that map them, the http server, the TLS server on SChannel (`--features selftest` only) |
| `ui/` | UI strip (HTML, vanilla JS, Tailwind source + build) |
| `ui/overlay.html`, `ui/js/overlay.js` | overlay page: suggestion rows, history list, launch question |
| `ui/js/suggest.js` | address-bar side of suggestions (keys, selection, restore) |
| `ui/js/bookmarks.js` | the star (UI page), the editor and list with its import/export result line (overlay page); keeps no state |
| `ui/js/menu.js`, `ui/js/settings.js` | menu and settings pages in the overlay; draw and report only |
| `ui/js/security.js` | draws the connection indicator Rust decides; its button opens the site panel |
| `ui/js/site.js` | the site information panel (overlay); draws and reports only |
| `ui/js/update.js` | the update page (overlay): the versions, the release notes as text, progress and failures; reports its buttons only |
| `ui/js/extensions.js`, `ui/js/ext-button.js` | Extensions page and the extensions button's list (overlay), the button (strip) |
| `ui/js/extask.js`, `ui/js/webstore.js` | the store question (overlay) and the address box's "Add"/"Remove" button |
| `docs/` | the spec (install, features, privacy and security, extensions, this page; index in `docs/README.md`), v0.2 and v0.3 design notes, manual test checklists, v0.3 licensing note |
| `assets/` | app icon and the script that draws it |
| `.cargo/config.toml` | links the C runtime into both exes (`+crt-static`) |
| `deny.toml` | what `cargo deny check` allows: advisories, licences, sources (CI runs it) |
| `rustfmt.toml`, `.gitattributes`, `.git-blame-ignore-revs` | formatting (120 columns), LF line endings, the formatting commit `git blame` skips |
| `build.rs`, `build/res.rs` | embeds the icon, the version (Properties > Details) and, for Setup, its manifest in the exe; stops a release build without `+crt-static` |
| `build/make_notices.py`, `build/licenses/` | writes `THIRD-PARTY-NOTICES.txt` from `Cargo.lock`; licence texts two crates do not carry |
| `THIRD-PARTY-NOTICES.txt` | licences of every crate built into the exes (generated) |
| `CHANGELOG.md`, `SECURITY.md` | what each release changed; how to report a security problem |
| `CONTRIBUTING.md` | how to build, check and send a change |
| `ROADMAP.md` | what is planned next, as outcomes |
| `rust-toolchain.toml` | the exact Rust release CI and releases build with, its components and target; `rust-version` in `Cargo.toml` is the oldest one the `msrv` job still builds with |
| `.github/workflows/` | `ci.yml` lint and tests on Windows, and the `msrv` build with the oldest Rust; `release.yml` a draft release for a `v*` tag |
| `.github/dependabot.yml` | weekly, grouped update pull requests for Cargo (the WebView stack apart) and GitHub Actions, a week after each release (security updates at once) |
| `.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/` | pull request and issue forms |
| `.github/CODEOWNERS`, `.github/rulesets/` | who reviews pull requests; the branch and tag rules to import in the repository settings |
| `installer/src/` | Setup: `main.rs` command line and dispatch, `wizard.rs` window and webview, `page.rs` the wizard's pages and commands, `choices.rs` the answers and the `settings.json` merge, `install.rs` files, shortcuts and registry, `uninstall.rs`, `system.rs` Win32 calls, `paths.rs`, `cli.rs` |
| `installer/ui/` | the wizard page (`setup.html`, `setup.js`); styled by `ui/dist/app.css` |
| `installer/build.rs` | packs the compressed `taser.exe` and notices, the logo and the version into Setup |

Profile data lives in `%LOCALAPPDATA%\Taser`.
