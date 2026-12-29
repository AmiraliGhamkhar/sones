# Phase 12 — Final Production Audit and Release Readiness

> **Status update (2026-12-22, v0.3.1 at `84b1f8b`).** This audit was written
> on 2026-12-11 against a workspace without a Rust toolchain. It is kept
> unchanged below as a historical record. Since then several findings were
> fixed in code and the Rust/Windows checks it could not run now run in
> Windows CI (`.github/workflows/ci.yml`: `cargo fmt --check`,
> `cargo check`/`clippy -D warnings` with all features, `cargo test` including
> desktop `SendInput` tests with `SONES_REQUIRE_INPUT_DESKTOP=1`, and the
> release build). Current state of each finding:
>
> | Finding | Status now | Evidence |
> |---|---|---|
> | C-01 executable does not start the production UI | **Resolved** (M2, `920d02b`) | `src/main.rs` `run_interactive` → `app::desktop::run` → `build_windows_core` + `ApplicationService::spawn` + native `ui::overlay::Overlay` |
> | C-02 legal redistribution gate | **Partly resolved, still open** | Root `LICENSE` (GPL-3.0-or-later) and `license = "GPL-3.0-or-later"` in `Cargo.toml` added (`6827c74`). Still open: `packaging/release-approval.toml` all three gates `blocked`; `packaging/THIRD-PARTY-NOTICES.txt` is a placeholder; every entry of `packaging/dependency-license-manifest.json` is `pending_legal_review`; `third_party/dasp_sample` has no license text file; model rights/attribution not reviewed |
> | C-03 SPSC queue aliasing | **Repaired; covered by CI tests** | `src/audio/queue.rs` per-slot `AtomicU32` (no `unsafe`, since 2026-12-29; earlier per-slot `UnsafeCell<f32>`) |
> | H-01 partial `SendInput` | **Repaired** (no clipboard retry after a short send) | `src/injection/injector.rs` `partial_send`; `tests/injection_core.rs` |
> | H-02 focus check / `SendInput` not atomic | **Open (inherent to Win32)**, mitigated | Per-sentence window binding, revalidation before every chunk, `GetLastInputInfo` checks (`src/injection/binding.rs`, `focus.rs`) |
> | H-03 plaintext recovery in roaming `%APPDATA%` | **Resolved** (M3, `f0f242b`) | DPAPI current-user sealing in `src/injection/protect.rs`; store in `%LOCALAPPDATA%\Sones\recovery.bin` (`config::local_data_dir`) |
> | H-04 stream pause failure hidden | **Resolved** (M3) | `src/audio/cpal_host.rs` `stop` returns `AudioError::DeviceError` on a pause failure unless the device already reported an error |
> | H-05 no clinical / speech accuracy evidence | **Partly addressed, still open** | Synthetic TTS benchmarks only (latest: `docs/benchmark-v0.3.1-nursing-reports.md`); real-speech protocol (`docs/real-speech-protocol.md`) not yet run |
> | H-06 licence/activation verification | **Open** | Phase 9 is design only (`docs/phase9-licensing-security-design.md`) |
> | M-01 non-atomic recovery replace | **Resolved** | `src/injection/recovery_store.rs` writes a temp file then `std::fs::rename` (replace-existing) |
> | M-02 unbounded clipboard snapshot | **Resolved** | `src/injection/clipboard.rs` `MAX_SNAPSHOT_BYTES` = 16 MiB |
> | M-03 generic UI message claims text was kept | **Open** | `src/ui/floating.rs` `error_message_fa` fallback still says «متن ثبت‌شده حفظ شده است» for any unclassified error |
> | M-04 SBOM / dependency pruning | **Open** | Mechanical inventory only |
> | L-01 `PipelineSpec::max_frames` unused | **Open** | `src/audio/pipeline.rs` chunks on `block_frames` only |
> | L-02 `--transcribe` prints transcript | **Unchanged (by design)** | |
>
> **Release process note.** Pre-releases v0.2.0-rc.1 … v0.3.1 were built
> by `.github/workflows/release.yml` (packaging with
> `packaging/stage_package.ps1` and `packaging/build_installer.ps1`) without
> running the approval gate in `packaging/build_windows.py`, so they have not
> passed the licensing/product/installer approval gates. Since 2026-12-22 the
> workflow runs `build_windows.py --check-only` first; while it reports
> `RELEASE BLOCKED`, the draft release is forced to a pre-release and its
> notes say it is not approved for distribution, with the reason. The overall decision below therefore still stands for a
> production (non-pre-release) distribution: **NO-GO** until C-02, H-05 and
> the Windows installer tests (`packaging/WINDOWS-TEST-REPORT.md`, all
> "Not run") are closed.

**Audit outcome: NO-GO.** This is a source/workspace audit, not production acceptance. No Rust compiler, Rust formatter, Clippy, Windows host, installed models, or installer artifact is available here. No clinical-accuracy or Windows-safety claim is made. Findings below distinguish directly observed source facts, a focused source repair, and unverified behavior.

Audit scope: current worktree on `arena/c49c5b90-sones`, including the prior Phase 6–11 changes. Existing workspace changes were preserved. No production feature was added. Two focused code repairs were made: the SPSC queue's aliasing-unsafe storage access, and suppression of automatic clipboard retry after a partial `SendInput` result. Neither repair could be compiled or exercised in Rust in this environment.

## A. Findings

### Critical

**C-01 — The shipped/default executable does not start the production dictation UI or live capture. OPEN.**

- `src/main.rs:92-99` calls `app::run_with(config, Box::new(NullUi::idle()))`.
- `src/app/mod.rs:88-105` creates `NullAudioSource`, not the CPAL/WASAPI capture host.
- The production-core constructor is separate at `src/app/composition.rs:510-523`; its `ApplicationService` starts at line 533. A repository-wide reference search found no caller of `build_windows_core` or `ApplicationService::spawn` from `main` or another renderer.
- `src/ui/floating.rs` is a snapshot/mailbox contract, not a native window renderer. The `WS_EX_NOACTIVATE` UI code found is in the injection lab, not an integrated production overlay.

**Impact:** with the expected models installed, normal launch enters a headless legacy loop, not a usable dictation product; in this checkout, it exits earlier because those models are absent. Focus preservation, user interaction, recovery review, and Windows acceptance cannot be certified. No focused repair was attempted because there is no production renderer to connect; that is substantial product work, not a safe audit patch.

**C-02 — Legal redistribution gate is explicitly unresolved. OPEN; absolute release blocker.**

- `src/license/mod.rs:11-17` identifies TinyASR as GPL-3.0-or-later and flags corresponding-source/permission obligations; lines 34-37 say the app's own root `LICENSE` is pending.
- `src/license/mod.rs:41-62` lists expected recognizer/paragraph/language-ID models, Silero VAD, and YODAS attribution. The workspace has no `models/` directory, so the actual files, exact versions, hashes, notices, and rights were not inspected.
- `packaging/release-approval.toml:4-12` remains `status = "blocked"`; `packaging/assets/manifest.json:2-6` has no assets; `packaging/THIRD-PARTY-NOTICES.txt:3-10` is an explicit placeholder.
- The 46-entry mechanical Cargo inventory is `packaging/dependency-license-manifest.json`, status `inventory_only_not_approved_for_distribution`. It records two known gaps: root `sones` has no declared license/root `LICENSE`, and vendored `dasp_sample` declares MIT OR Apache-2.0 but has no license-named text file. The `syn` 2.x entry is mapped to its actual `third_party/syn2` source directory.

**Impact:** no release artifact may be built or distributed. A code inventory does not establish a redistribution grant, GPL compliance, model rights, or complete notice/source delivery.

**C-03 — SPSC audio queue previously created overlapping whole-slice references across producer and consumer. REPAIRED IN WORKTREE; Rust validation pending.**

- The former implementation used `&mut *UnsafeCell<Box<[f32]>>` on the producer and `&*...` on the consumer. Those references covered the whole allocation and could alias even when the threads accessed different ring indices, violating Rust's aliasing rules and making the unsafe `Sync` implementation unsound.
- The current `src/audio/queue.rs:61-84, 130-167` stores per-slot `UnsafeCell<f32>` and accesses each cell through its raw pointer under the SPSC head/tail acquire-release protocol. This avoids creating simultaneous whole-buffer `&mut [f32]` / `&[f32]` references.
- Existing concurrent order/accounting test: `src/audio/queue.rs` near the end of the file. **It has not run**; Miri/sanitizer validation is also unavailable.

### High

**H-01 — Partial OS input can be ambiguous; automatic fallback is now suppressed, but recovery is not an end-to-end verified UX. PARTIALLY REPAIRED.**

- `src/injection/sendinput.rs:49-81` receives an event count, attempts a best-effort key-up when the API stops after a key-down, and returns only complete UTF-16 unit counts.
- `src/injection/injector.rs:291-317` converts a partial result into a text-boundary prefix/tail. A short OS insertion can stop inside a surrogate pair or leave uncertainty about whether a character appeared.
- The previous flow could automatically paste that tail after partial keyboard insertion. The current flow sets `partial_send` and skips clipboard fallback after any short `SendInput` result; test expectations were changed/added in `tests/injection_core.rs` to cover BMP and surrogate-pair partial cases. **These Rust tests are unexecuted.**
- Even with the patch, text already inserted by Windows cannot be rolled back reliably. The user must be shown that delivery is uncertain and review recovered text; the unconnected UI means this path has no production acceptance evidence.

**H-02 — Focus validation and injection are not atomic; wrong-target input remains a race risk. OPEN.**

- `src/injection/injector.rs` revalidates, then separately calls `send_unicode`; the clipboard path similarly revalidates before a later Ctrl+V (`clipboard_fallback`).
- The foreground/focus can change between the final query and `SendInput`. Windows provides no atomic “inject only if this HWND remains focused” operation in this implementation. No focus activation/foreground restoration is attempted, which is good, but that does not eliminate the TOCTOU interval.
- The code's guarded design is not proof of focus safety. No production overlay, real target matrix, race test, or Windows verification was run.

**H-03 — Recovery text is plaintext, stored under roaming `%APPDATA%`, without explicit Windows ACL or DPAPI protection. OPEN.**

- `src/config/mod.rs:481-501` selects `%APPDATA%\Sones` on Windows; `src/app/composition.rs:516` stores recovery there.
- `src/injection/recovery_store.rs:77-124` serializes pending text as readable TOML. `set_private_file_permissions` is Unix-only (`:145-150`); on Windows it is a no-op and relies on inherited profile ACLs. A source search found no DPAPI calls.
- `%APPDATA%` is a roaming-profile location, so this is not a demonstrated local-only guarantee in managed Windows environments. No Windows ACL inspection, DPAPI test, or enterprise profile/synchronization test was performed.

**Impact:** pending medical text may be readable to principals allowed by the profile ACL and may roam under some managed-profile configurations. The user can review/copy/clear it through core methods, but the production UI is not connected. Do not claim encryption at rest or strict non-roaming behavior.

**H-04 — Stream shutdown hides pause failures. OPEN.**

- `src/audio/cpal_host.rs:298-303` discards `self.stream.pause()`'s result and reports stop success. `CaptureSession::stop` then closes/snapshots its queue (`src/audio/capture.rs` around lines 86-106).
- If pause fails, the application has no evidence that the callback has stopped before it closes/drains the queue. Failure propagation and callback quiescence therefore are not established. No Windows/WASAPI run validated this path.

**H-05 — No clinical fidelity or speech accuracy evidence. OPEN.**

- Processing defaults to enabled (`config/default.toml`, `[processing]`), and `src/processing/terminology.rs:25-35` allows `safe_lexical`, `abbreviation_expansion`, and `specialty_terminology` rules automatically; context-dependent rules are opt-in and `unsafe` rules are blocked.
- The rule table says it mechanically ports 835 rules (`data/corrections.toml` header). Numeric/negation guards and extensive text tests exist, but no authorized Persian/mixed clinical audio set or human-reviewed clinical outcome exists; `docs/phase10-test-and-benchmark-report.md:31-49` explicitly records no accuracy result.

**Impact:** deterministic transformations and tests do not establish clinical equivalence. Medication, dosage, number, unit, and negation safety cannot be signed off.

**H-06 — License/activation signature verification and private-key isolation are absent.**

- `src/license/mod.rs` renders a static notice report; it does not verify a signed entitlement or asset-license signature. No DPAPI, signing key, or key isolation implementation was found in application source.
- This is consistent with Phase 10's explicit note that activation and Ed25519/TLS/DPAPI client logic were not implemented (`docs/phase10-test-and-benchmark-report.md:51-55`). No private key was identified by a source text scan, but that is not a full secret-scanning assurance.

### Medium

**M-01 — Windows recovery replacement can lose the prior file on interruption. OPEN.** `src/injection/recovery_store.rs:137-143` deletes the existing destination before renaming the temp file on Windows. A crash/error in the gap can destroy the only previously persisted recovery copy. The write is not an atomic replacement on this code path.

**M-02 — Clipboard snapshot memory use is unbounded. OPEN.** `src/injection/clipboard.rs` `copy_out` uses `GlobalSize` and clones the entire data block into a `Vec`; `snapshot` repeats this for supported clipboard formats. There is no per-format or aggregate byte cap. A very large clipboard payload can cause high memory use or process failure before the fallback refuses/restores. No clipboard-size stress test was run.

**M-03 — Stop/recovery and generic UI diagnostics can overstate persistence. OPEN.** `src/ui/floating.rs` `error_message_fa` maps many unrelated failures to a generic message asserting text was preserved; that claim is not established if persistence itself failed. The recovery core does surface `Error::Io`, but the Persian display mapping is not sufficiently specific for a verified recovery claim.

**M-04 — Dependency pruning and full target-specific SBOM are not verified.** The 46 Cargo.lock inventory is conservative and includes target-/feature-conditional lock entries. No `cargo tree`, `cargo-machete`, compiler metadata, or produced Windows binary was available to establish the exact linked Windows dependency set or prove unused dependency absence. The inventory is not a complete SBOM or legal review.

### Low

**L-01 — `PipelineSpec::max_frames` is currently not consumed by `AudioPipeline`.** The implementation chunks on `block_frames`; the field's public documentation suggests a separate maximum-input bound that is not enforced. This is a maintainability/API-contract mismatch, not evidence of unbounded allocation: the current loop processes input in fixed subchunks.

**L-02 — `--transcribe` intentionally writes the recognized transcript to stdout.** `src/main.rs` documents this CLI behavior. It is distinct from ordinary diagnostic logs, but shell redirection/terminal history can persist the transcript; production guidance should discourage use with patient recordings unless the operator understands that output path.

## B. Architecture and behavior audit summary

- **Boundaries/ownership:** audio queue/capture, ASR worker/controller, processing, injection, recovery, and UI mailbox have identifiable seams. `ApplicationCore`/`ApplicationService` separate work from a renderer conceptually, but the renderer and entry-point wiring are missing. That is a product blocker, not a circular-dependency finding.
- **Concurrency:** one SPSC queue and worker-owned ASR engine are intended; the queue's previous aliasing unsoundness is repaired at source. Only per-slot queue accesses were reviewed statically. The Cpal stop/pause propagation issue remains.
- **Errors:** typed errors are generally used, but ignored pause errors and generic “text preserved” UI copy weaken end-to-end guarantees.
- **Audio/ASR:** config bounds the queue to 100–60,000 ms; the queue rounds to a power of two and counts drops. Conversion/downmix/resampling and local model validation are present. No real WASAPI callback, model load, event ordering, or shutdown behavior was executed here. There are no model files in this workspace.
- **Medical integrity:** number/unit spans, selected medication-frequency tokens, negation markers, and BiDi logical/display separation are explicit in source. They remain algorithmic controls, not clinical validation. The simplified BiDi display path explicitly is not full UAX #9 (`src/processing/bidi.rs` module docs).
- **Windows integration:** Win32 code revalidates HWND/class/style, uses Unicode `SendInput`, and has conservative clipboard-format policy. Unsupported controls are refused by `classify_target`. The injection lab has a no-activate test surface, but no connected production overlay or Windows evidence exists.
- **Privacy/network:** source inspection found no application HTTP client/socket/telemetry implementation and no transcript field in ordinary tracing events; the CLI transcript is an explicit stdout result. This is source inspection only: no executable was built and no network capture performed. Recovery is plaintext as detailed above.
- **Dead code/dependencies:** the write-only `CpalStream.started` field was removed during audit. No Cargo-based dead-code, dependency, or warning analysis could run. `PipelineSpec::max_frames` remains unused.

## C. Focused remediation performed

1. **SPSC storage aliasing:** `src/audio/queue.rs` now allocates per-sample `UnsafeCell<f32>` cells and reads/writes individual cells rather than making whole-buffer shared/mutable references concurrently.
   *Update 2026-12-29:* the slots are now `AtomicU32` (sample bits, relaxed
   loads/stores ordered by the head/tail acquire/release pairs). The queue has
   no `unsafe` and no `unsafe impl Sync`, so a misuse of its safe API (two
   producers) can no longer cause undefined behaviour.
2. **Partial input retry:** `src/injection/injector.rs` now avoids automatic clipboard fallback after a short `SendInput` insertion. `tests/injection_core.rs` has new/updated tests for partial BMP delivery and a short count inside a surrogate pair. These changes are not compiled or tested in Rust here.
3. **Dead field:** removed the write-only `CpalStream.started` field and assignments from `src/audio/cpal_host.rs`.

Not repaired in this audit: production UI/entry point, unresolved legal/model gate, DPAPI/ACL and roaming-profile decisions, focus TOCTOU, Cpal pause error propagation, recovery-file atomic replacement, clipboard caps, and clinical evidence. These require design decisions, Windows tooling, or product/legal work beyond a safe isolated patch.

## D. Test and build evidence

| Check | Evidence | Result |
|---|---|---|
| `python scripts/test_benchmark_asr.py` | Executed in this turn; `Ran 6 tests`, `OK` | Pass (benchmark harness only) |
| Python syntax for `packaging/build_windows.py` | `python -m py_compile` executed | Pass (packaging script only) |
| Dependency inventory consistency | Executed Python comparison of all 46 `(name, version)` entries and exact vendored metadata/license-text paths | Pass (mechanical consistency only) |
| `git diff --check` | Executed after audit edits | Pass |
| `cargo fmt --check` | Attempted; shell reports `cargo: command not found`, exit 127 | Not run |
| `cargo clippy --all-targets --all-features -- -D warnings` | Attempted; `cargo` unavailable, exit 127 | Not run |
| `cargo test --all-targets --all-features` | Attempted; `cargo` unavailable, exit 127 | Not run |
| `cargo build --release --target x86_64-pc-windows-msvc --features cpal` | Attempted; `cargo` unavailable, exit 127 | Not run |
| Rust tests including new queue/injection tests | No `cargo`/`rustc` | Not run |
| Windows binary, installer contents, clean install/upgrade/uninstall, offline launch, asset integrity/corruption, non-admin, signing | No Windows host, model assets, or installer output | Not run |
| Network/telemetry capture, Windows ACL, DPAPI, focus-race, clipboard stress | No executable/Windows host | Not run |

No test is reported as passing based solely on inspection. The newly repaired Rust code is pending toolchain validation.

## E. Final dependency and model/license inventory

The mechanical lockfile inventory is `packaging/dependency-license-manifest.json` (46 package/version records, including the root `sones` record). Exact `vendor_path`, declared license expression, and discovered license-named files are listed per record. This set includes platform/feature-conditional lock entries and must not be mistaken for the precise Windows link set. `dasp_sample` has no discovered license-named text; root `sones` has no license declaration or root `LICENSE`. All entries are `pending_legal_review`.

| Item | Source-tree declaration/evidence | File present here? | Distribution disposition |
|---|---|---:|---|
| TinyASR code | GPL-3.0-or-later; `third_party/tinyasr/LICENSE`, `src/license/mod.rs` | Yes (source/license) | Blocked until complete corresponding-source/permission review and app licensing decision |
| TinyASR recognizer/optional `tinypar`/`tinylid` | `src/license/mod.rs:41-47` lists expected names and GPL claim | No `models/` directory | Exact asset rights, versions, checksums, and redistribution not verified |
| Silero VAD | MIT claim in `src/license/mod.rs:49-55` | No model asset | Exact file/version/notice not verified |
| YODAS v3 training data | CC BY 3.0 attribution claim in `src/license/mod.rs:56-62` | No model/metadata | Attribution and model-specific obligations not verified |
| Rust crates | 46 records in `packaging/dependency-license-manifest.json` | Vendored source mostly present | Mechanical inventory only; notices/source duties unreviewed; `dasp_sample` text gap |
| Application license | `APP_LICENSE` pending at `src/license/mod.rs:34-37` | No root `LICENSE` | No distribution license decision |
| Installer tool | Inno Setup 7.1.1 target in `packaging/`; approval record blocked | No installer | Tool version/terms acknowledged in design only; no production compiler execution |

The existing runtime `--licenses` report is not an asset signature verifier and does not prove authorization. The distribution path is **not legally approved**.

## F. Known limitations and release gates remaining

- Restore Rust 1.97.0/Cargo and run formatting, all-target/all-feature checks, Clippy, default and all-feature tests, and Windows-target build; resolve any resulting errors/warnings.
- Run Miri or another suitable concurrency/sanitizer validation of the queue repair, plus stress tests for the new partial-input behavior.
- Implement and connect a production renderer/overlay and route normal Windows launch through `build_windows_core`/`ApplicationService`; then test focus invariance, no-activate behavior, recoverability, and shutdown on supported Windows versions.
- Decide and implement a local-only, appropriately protected recovery-storage policy (including whether DPAPI is needed), and make recovery writes atomic on Windows; test inherited ACLs and roaming-profile behavior.
- Surface Cpal pause/stop failures and prove callback quiescence before draining/closing the queue.
- Bound clipboard snapshot size and test refusal without destructive clipboard changes.
- Obtain written licensing approval, set the application license, resolve `dasp_sample`'s notice gap, audit exact model bytes/rights/attributions and corresponding source, and replace the blocked notice placeholder.
- Provision approved model assets locally with hashes; verify no post-install network/model fetch and validate missing/corrupt asset diagnostics.
- Perform independent clinical fidelity review with authorized Persian/mixed medical speech, emphasizing medications, number, dosage, units, negation, and ambiguity. No clinical accuracy claim is supported now.
- Build and inspect an actual installer; execute fresh install, upgrade, uninstall, offline install/first launch, asset corruption/missing cases, and standard-account installation. Signing must remain explicitly unsigned unless a real certificate signing and verification run is recorded.

## G. Release decision

# **NO-GO**

This decision is based on source evidence and explicit failed/unavailable gates, not on a presumption that tests pass. The normal executable is not the production dictation UI, the TinyASR/model and application licensing path is unresolved, no model assets or installer exist, and required Rust/Windows/clinical validation did not run. Do not package or distribute until all applicable blockers above are closed with evidence.
