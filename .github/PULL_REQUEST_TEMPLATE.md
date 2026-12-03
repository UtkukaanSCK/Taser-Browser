## What changed

<!-- One or two sentences. -->

## Why

<!-- The problem it fixes or the issue it closes (e.g. "Fixes #12"). -->

## How it was checked

<!-- Tick what you ran. Leave a box empty if you could not run it, and say why. -->

- [ ] `cargo clippy --workspace --all-targets --locked`
- [ ] `cargo clippy --workspace --all-targets --locked --features selftest`
- [ ] `cargo test --workspace --locked`
- [ ] In-app self-test on Windows (`DONE failures=0`)
- [ ] Docs updated (`docs/`, the README shortcuts table, `CHANGELOG.md`), or not needed
