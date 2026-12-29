# Contributing to sones

## Merge gate

Never merge into `main` unless the **Windows x64 CI job is green** on the
pull request's head commit. `main` must always compile, pass formatting,
pass Clippy with `-D warnings`, and pass the full test suite.

A change counts as verified only when the commands below were run and their
output was seen. Do not describe a check as passing based on reading the code.

## Required local checks

```bash
cargo fmt --all --check
cargo check --all-targets --all-features --offline
cargo clippy --all-targets --all-features --offline -- -D warnings
cargo test --offline --no-fail-fast
cargo test --all-features --offline --no-fail-fast
```

Windows-only code (`cfg(windows)`: Win32 injection, WASAPI capture, overlay)
is verified by the Windows CI job. On Linux, `--all-features` needs the ALSA
development headers (`libasound2-dev`).

Dependency changes (new crate, version bump, re-vendoring) also need
`cargo deny check` (policy in `deny.toml`: RustSec advisories, allowed
licences, duplicate versions, no registry or git sources). It needs network
access for the advisory database, so it is a maintainer check rather than a
CI step; the distribution licence gate is still
`packaging/release-approval.toml`.

## Tests that need model files

Tests that need the TinyASR or VAD model files must skip with a printed
`SKIP:` reason when `models/` is absent. They must never panic. CI
provisions the pinned models, so these tests still run there.

## Rules

- Do not edit `third_party/` by hand. Re-vendor with `scripts/vendor_deps.py`.
- Do not silence lints with `#[allow]`, weaken `#![deny(missing_docs)]`,
  delete tests, or loosen assertions to make a build pass.
- The clinical safety invariants in `src/processing` are binding.
