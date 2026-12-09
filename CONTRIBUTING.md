# Contributing to Taser

Thank you for helping. This page says what a change needs before it can be
merged. The spec for what Taser does is in [docs/](docs/README.md); read the
section for what you are changing first.

## What you need

Taser builds on Windows only: the crate does not compile for Linux.

- Windows with the Microsoft Edge WebView2 Runtime (Windows 11 has it)
- Rust, with `clippy` and `rustfmt`: run `rustup toolchain install` in the
  folder to get the release `rust-toolchain.toml` names. The code must also
  build with 1.90, the `rust-version` in `Cargo.toml`, so use nothing newer
  (CI's `msrv` job checks that)
- Python 3, to regenerate `THIRD-PARTY-NOTICES.txt` after a dependency change
- The Tailwind CSS v4.3.5 standalone CLI, only when you change the UI styles

Build and run steps are in [docs/development.md](docs/development.md#build-and-run).

## Checks

CI (`.github/workflows/ci.yml`) runs these on Windows for every push and
pull request, with the toolchain `rust-toolchain.toml` names and with
`RUSTFLAGS=-D warnings`, so any warning fails the build:

```sh
cargo fmt --all --check
cargo deny --locked check
cargo clippy --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked --features selftest
cargo test --workspace --locked
python -X utf8 build/make_notices.py
git diff --exit-code -- THIRD-PARTY-NOTICES.txt
./tools/tailwindcss.exe -i ui/input.css -o ui/dist/app.css --minify
git diff --exit-code -- ui/dist/app.css
cargo build --release --locked
TASER_EXE=target/release/taser.exe cargo build --release --locked -p taser-setup
```

The release builds run with `RUSTFLAGS="-D warnings -C target-feature=+crt-static"`:
a `RUSTFLAGS` variable replaces `.cargo/config.toml`, and a release build
without the static C runtime stops. The `taser-setup.exe` it builds is kept
on the run's page for a week.

Rust is formatted by `cargo fmt` with `rustfmt.toml` (120 columns), and
every text file is stored with LF line endings (`.gitattributes`); CI fails
otherwise. To make `git blame` skip the one big formatting commit, run
`git config blame.ignoreRevsFile .git-blame-ignore-revs` once.

`--workspace` covers Taser and Setup (`installer/`, package `taser-setup`).
Run them before you open a pull request.

CI runs the in-app self-test too, in a workflow of its own
(`.github/workflows/selftest.yml`: on a pull request one job per suite, in
parallel, about five minutes; on a push to `master` the whole self-test in one
job, about twelve). It is not a required check yet, so a red run does not
block a merge, but read it: its log is kept on the run's page for a week
(docs/development.md "The self-test on a hosted runner"). Run it on your
Windows PC too when your change touches behaviour, and say in the pull
request whether you did:

```sh
XB_SELFTEST_DIR=selftest-out cargo run --release --features selftest
# the last line of selftest.log ends with: DONE failures=0 checks=<n>
```

To run one suite, set `XB_SELFTEST_SUITES=<name>` (docs/development.md
"Suites"). If you add or remove self-test checks, update `EXPECTED_CHECKS` and
the `checks` of their suite in `src/selftest.rs`. A `--features selftest` build is for testing only and is
never distributed. See [docs/development.md](docs/development.md#checks).

## Generated files

Never edit these by hand. Change the source and run the generator:

| File | Source and generator |
| --- | --- |
| `ui/dist/app.css` | `ui/input.css`, Tailwind v4.3.5; a new JS file needs an `@source` line |
| `assets/*.ico` | `assets/make_icon.py` |
| `docs/media/*.svg` | `docs/media/make_media.py` |
| `THIRD-PARTY-NOTICES.txt` | `build/make_notices.py`; rerun after any dependency change, CI checks it |

## Pull requests

1. Create a branch from `master`. Direct pushes to `master` will be blocked.
2. Make the change, with its tests and the docs it affects. The spec pages
   under `docs/` must stay exact.
3. Open a pull request into `master` and fill in the template.
4. It is merged once CI is green and a code owner has approved it.

Keep a pull request to one change. Never invent timings or binary sizes,
and never claim a manual checklist step was done if it was not.

## Commit messages

Match the existing history (`git log`):

- Subject: imperative, plain English, says the user-visible behaviour. No
  prefix tags, no trailing period. UI words appear as they are on screen.
  For example: "Pick a site's permissions with buttons, not a dropdown".
- Body, wrapped at about 72 characters: what was wrong or missing, why it
  happened, and what it does now. Mention trade-offs and what moved in tests.
- Self-test changes: "New steps N-M: … EXPECTED_CHECKS <n>."

## Language

Code, comments, docs and commit messages are in English. UI text lives in the
string tables, one per language (`src/i18n/`): English is the default and has
every key, and another language is added as a table, never as text in the code
or in the pages. Add a string to `en.json` and ask for it by key; see
"Interface text" in [docs/development.md](docs/development.md).

## Security problems

Do not open a public issue for a security problem. Follow
[SECURITY.md](SECURITY.md) and report it privately.

## AI-assisted contributions

AI-assisted contributions are welcome, as long as you have run the checks
above and understand every line you send. Taser itself is built this way:
[CLAUDE.md](CLAUDE.md) holds the project rules an assistant follows, and
`.claude/skills/` holds its task notes. Do not put model names in commits,
code or docs. You are responsible for the change, whoever or whatever typed
it.
