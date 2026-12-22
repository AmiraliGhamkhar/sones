# Phase 10 — system test and benchmark report

> **Superseded in part (2026-12-22).** This report describes the workspace
> of 2026-12-11, which had no Rust toolchain, no models and no Persian audio.
> Since then: Rust tests, Clippy and the release build run in Windows CI;
> the desktop app is connected (`src/app/desktop.rs`); recovery text is
> DPAPI-sealed. Synthetic Persian speech benchmarks now exist —
> `docs/benchmark-fa-medical-synthetic.md`, `docs/benchmark-asr-config.md`,
> `docs/benchmark-v0.3.0-lexicon-biasing.md` and the primary set
> `docs/benchmark-v0.3.1-nursing-reports.md` (end-to-end WER 11.1 %, term
> recall 215/258, number accuracy 99/126 with biasing; TTS voices only).
> Still true: no real clinician speech has been measured, Phase 9
> activation is not implemented, and no clinical accuracy claim is made.
> Current per-finding status: `docs/phase12-final-production-audit.md`.

**Status: audit/harness prepared; system acceptance not run.** Report date: 2026-12-11 (UTC). This report deliberately separates source inventory and harness checks from Rust/Windows test results.

## A. Test report

### Executed in this workspace

- `python3 scripts/test_benchmark_asr.py`: **6 passed**. These cover benchmark scorer normalization, WER/CER zero-error behavior, model-load/CLI metric-line parsing, and annotation scoring for numbers/units, dosages, and negation.
- `python3 -m py_compile scripts/benchmark_asr.py scripts/test_benchmark_asr.py`: completed successfully.
- `benchmarks/manifest.example.toml`: parsed with Python `tomllib`; one sample entry.
- `git diff --check`: passed.
- `Cargo.toml`, `config/default.toml`: TOML parsed in the prior Phase 8 validation. This is not Rust compilation.

### Not executed

`cargo` and `rustc` are not installed/available in this workspace. Therefore **no Rust test, formatting check, Clippy run, release build, or Windows test is reported as passing**. No activation test suite exists yet: Phase 9 produced a design gate only, not a licensing implementation. No UI foreground-invariance test can run because the production floating renderer is not connected to the executable.

A static source inventory found 151 `#[test]` attributes under `src/` and 261 under `tests/` (412 total textual attributes; this is not a `cargo test --list` result). Existing coverage includes:

- State machine and dictation lifecycle fixtures: `src/dictation/state.rs`, `src/dictation/mod.rs`, `tests/dictation_lifecycle.rs`.
- Audio queues, capture conversion/resampling, mocked host and shutdown: `src/audio/`, `tests/app_lifecycle.rs`.
- ASR event/transcript handling and optional local-model integration: `src/asr/`, `tests/asr_offline.rs`.
- Medical normalization, numeric/negation fidelity, terminology and BiDi regressions: `src/processing/`, `tests/medical_regression.rs`, and the other processing integration suites.
- Portable injection orchestration: `tests/injection_core.rs`; Windows-gated Win32 checks: `tests/injection_windows.rs`.
- New fake-host/fake-ASR/fake-injector composition tests: `tests/application_lifecycle.rs` (authored, not compiled or run here).
- Shutdown coordination: `src/app/shutdown.rs` and `tests/app_lifecycle.rs`.

The migrated medical text corpus contains 29 regression cases and a 21-case byte-identical baseline, but it is text-only. It is not recognition ground truth and does not measure audio accuracy.

## B. Benchmark dataset description

The reproducible runner is `scripts/benchmark_asr.py`; its starter manifest is `benchmarks/manifest.example.toml`. The starter manifest contains exactly one recording: the repository's public-domain JFK English speech WAV (`tests/data/jfk.wav`) and its reference sentence. It is a smoke/reference sample only.

There are **no authorized Persian, mixed-language, clinical/nursing, medication/dosage, vital-sign, fast/noisy, long-form, repeated-phrase, or negation recordings** in this checkout. The text-only clinical corpus must not be represented as audio data. The benchmark README requires authorization and local-only handling for any future recordings; patient or team recordings are not to be committed.

The runner computes aggregate WER/CER (NFKC + casefold + whitespace normalization; CER counts Unicode code points), exact phrase-presence annotation scores, decode RTF, observed first-partial time, finalization latency, wall time, sampled CPU time and peak RSS where available. It reports `audio_drops: null` because `--transcribe` bypasses the live audio queue. First-partial latency is only observed at CLI chunk boundaries (up to 500 ms granularity). It writes score metadata without transcript text by default and records commit/config/model/binary hashes and host information for reproducibility.

## C. Measured performance report

**No ASR or application performance measurements were made.** There is no Rust toolchain, built release binary, provisioned TinyASR/VAD model, or Windows hardware measurement in this workspace. No RTF, first-partial, finalization, CPU, RAM, live queue-drop, low-end CPU, or long-session memory-stability number is claimed. The benchmark harness is ready for an authorized local dataset after the release binary and local models are provisioned.

The WAV CLI instrumentation now emits first partial (when observed) and finalization duration alongside its existing text-free decode/RTF stats. It does not measure GUI scheduling, WASAPI callback health, or live queue backpressure.

## D. Accuracy report

**No recognition accuracy result is available.** The single JFK clip has not been transcribed in this environment. No WER/CER or clinical metric is claimed. Existing text processing regressions are deterministic transformation tests, not speech-recognition results. Clinical phrase-presence metrics in the new harness are annotation checks only and cannot establish clinical safety or equivalence of meaning.

Medication, dosage, number, unit, and negation disagreements must be treated as critical in future human-reviewed reports; optimizing aggregate WER must never justify changing clinical meaning.

## E. Remaining limitations

- Phase 7's production native floating interface remains unimplemented/unconnected; foreground-input-target invariance is unverified.
- The Phase 8 composition/service code and new fake-backend integration tests remain uncompiled and are not used by the executable's default startup.
- Phase 9 activation, Ed25519/TLS/DPAPI client logic, and offline activation tests are not implemented.
- The local recognition data is English-only and non-clinical; there is no suitable Persian/mixed/medical authorized speech set here.
- First-partial timing from the file CLI is chunk-observation time, not an internal engine timestamp.
- Live capture drops and UI-vs-audio scheduling require real Windows/WASAPI instrumentation and hardware runs.
- No clinical accuracy claim is supported.

## F. Release blockers

1. Install/provide the pinned Rust toolchain (1.97.0) and run `cargo fmt --all --check`, `cargo check --all-targets --all-features --offline`, `cargo clippy --all-targets --all-features --offline -- -D warnings`, and both default/all-feature `cargo test` suites.
2. Provision and hash the exact local ASR model assets; run the offline ASR smoke and benchmark on Windows.
3. Implement and connect the production floating UI; verify open/update/close preserve the foreground input target on Windows.
4. Complete Phase 9 licensing only with audited Ed25519/TLS/DPAPI dependencies; add and execute its security test suite. Licensing must not be considered a release feature yet.
5. Obtain authorized, de-identified Persian/English/mixed and clinical-domain recordings with reviewed references; run and human-review the benchmark across the requested speech conditions.
6. Measure release performance on representative and low-end Windows hardware, including CPU/RAM, queue drops, thread-count and low-CPU comparisons, long-session memory, and GUI/audio concurrency.
7. Review all critical clinical fidelity failures individually and preserve a signed-off, reproducible report. No clinical accuracy or production readiness claim before those gates pass.
