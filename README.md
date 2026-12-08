# sones

Offline Persian/English **medical dictation** for Windows, written entirely in
Rust. Microphone → on-device speech recognition (TinyASR) → deterministic
text pipeline → Windows text injection (Phase 3) with a floating overlay.

> **Status: Phase 1 — foundation.** Engine/session/config/logging/CI skeleton
> is in place; capture, injection and UI land in Phase 2–3. The project is a
> dictation aid, not a medical device.

## Layout

| Path | Purpose |
|---|---|
| `src/app` | startup, wiring, main loop, graceful shutdown |
| `src/audio` | capture contract (mono f32 @ 16 kHz) and source boundary |
| `src/asr` | ASR engine boundary + TinyASR adapter (`src/asr/tiny.rs`) |
| `src/session` | dictation session state machine |
| `src/processing` | deterministic text pipeline (stage boundary) |
| `src/windows` | Win32 entry glue (console control handler) |
| `src/ui` | UI boundary (egui overlay lands Phase 2) |
| `src/license` | third-party license inventory (`sones --licenses`) |
| `src/config` | TOML config schema, loading, validation |
| `src/diagnostics` | structured logging (tracing), build info |
| `src/error` | centralized error types |
| `config/default.toml` | default configuration (embedded + shipped) |
| `third_party/` | vendored dependency sources (see below) |
| `scripts/vendor_deps.py` | re-vendors `third_party/` from GitHub tags |

## Build & test

```bash
rustup toolchain install 1.97.0   # rust-toolchain.toml pins it
cargo build --release             # Windows x64 binary: target/release/sones.exe
cargo test
cargo fmt --all --check
cargo clippy --all-targets --all-features --offline -- -D warnings
```

`sones --licenses` prints the third-party inventory; `--version` prints build
info. Configuration: `SONES_CONFIG=<path>` or `%APPDATA%\Sones\config.toml`
(`~/.config/sones/config.toml` on Unix); see `config/default.toml`.

Models are **not** in this repository (runtime assets): supply the
uncompressed TinyASR files `models/en-fa.tzf` + `models/silero_vad.onnx` from
<https://github.com/dkaraush/tinyasr> (the engine loads uncompressed `.tzf`).

## Offline dependency policy

The build environment cannot reach crates.io. Every dependency is therefore
**vendored as source** in `third_party/` from its official GitHub repository at
an exact tag (or commit, for tinyasr), and wired in with `[patch.crates-io]`
path entries. `cargo build --offline` works with zero network and `Cargo.lock`
is checksum-free and fully reproducible. `scripts/vendor_deps.py` re-creates
`third_party/` from the pins in its `SPECS` list. Dependency rationale (why
each crate is needed) is documented inline in `Cargo.toml`.

## Licensing (important — Phase 0 blocker B1)

The ASR engine **tinyasr (code and models) is GPL-3.0-or-later**. Because it
is linked into the binary, distributing `sones.exe` requires either releasing
the complete corresponding source under GPL-3.0-or-later or obtaining written
permission from the tinyasr author. Do not ship closed-source builds until
this is resolved. Run `sones --licenses` for the full inventory (including
Silero VAD (MIT) and the YODAS CC-BY attribution that travels with the
models). This is inventory, not legal advice.
