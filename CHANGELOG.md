# Changelog

All notable changes to sones. Versions follow [SemVer](https://semver.org/);
the format follows [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

### Step 4 — real-speech evaluation tooling
- `sones eval` subcommands: `record` (one prompt at a time, 16 kHz mono WAV
  via the app's capture chain, saved outside the repository, resumable,
  manifest CSV), `sheet` (printable RTL reading sheet), `check` (manifest and
  WAV integrity), `run` (offline ASR + text pipeline over the dev or test
  split; Markdown + JSON report with WER, CER, medical-term recall/precision,
  number and dose exact match, negation preservation/insertions,
  hallucinations on negative controls, latency) and `splits`.
- `data/eval/script.tsv`: 200 invented sentences in 8 categories with
  expected style-guide terms and negation cues; `data/eval/controls.tsv`:
  silence, room noise, cough/keyboard and non-medical speech controls;
  `data/eval/medical_terms.txt`: the term lexicon.
- Deterministic dev/test split: sentences by stable hash stratified by
  category; speakers in pairs, each speaker entirely in dev or test and
  reading only that split. The test split needs `--release` and runs once
  per release.
- `data/asr_corrections.toml` frozen: CI fails when it changes without a
  matching entry (fingerprint + dev-set evidence) in
  `data/eval/asr-corrections-changelog.md`.
- `docs/real-speech-protocol.md` rewritten as step-by-step instructions;
  Persian consent form `docs/consent-form-fa.md`.

## [0.2.0-rc.1] — 2026-12-14

First release candidate of the live-dictation and medical-style work
(phases 0–6). **Not clinically validated:** accuracy has been measured on
synthetic TTS speech only; review every dictated text before clinical use.
`docs/real-speech-protocol.md` describes the pending real-speech evaluation.

### Phase 0 — medical style guide (#10)
- `docs/medical-style-guide.md`: how clinical terms, abbreviations, units
  and doses are written. Owner decisions D3 (BID/TID/QID) and D4 (ASCII
  digits).

### Phase 1 — live sentence-by-sentence injection (#11)
- `injection.mode = "live"` (new default) types each finished sentence while
  the user is still speaking; `"on_stop"` keeps the previous behaviour.
- Append-only delivery: typed text is never backspaced or rewritten; Stop
  types only the remaining open sentence; repeated Stop types nothing.
- Partial text stays in the overlay and is never typed.

### Phase 2 — follow-focus (#12)
- `injection.target = "follow_focus"` (new default): each sentence goes to
  the text field focused when it is ready; `"locked"` keeps the field
  focused at Start.
- Password fields, Sones' own windows, read-only, disabled and non-text
  controls are never typed into; sentences wait in an overlay-visible queue
  and go to recovery at Stop.
- Fix: `ES_READONLY` is `0x0800` (was `0x0080`, `ES_AUTOHSCROLL`).

### Phase 3 — ASR quality configuration (#13)
- `asr.profile` = `quality` | `balanced` (default) | `low_end`; explicit
  `beam` / `threads` / `low_cpu` override it.
- TinyASR is given a monotonic clock, so re-decodes are paced by measured
  time; `asr.start_lang`; tinypar paragraph model loaded by default;
  silence fallback 1200 ms.

### Phase 4 — deterministic cleanup stage (#14)
- Filler removal («اِم», «اوم», «ممم», "um", "uh", utterance-initial «خب»)
  and adjacent exact-repeat collapsing (`processing.remove_fillers`,
  default on). Never next to a number, dose, unit or negation; «نه نه» and
  Persian reduplication are kept.
- 13 stable ASR misrecognition corrections (`data/asr_corrections.toml`).
- Typography pass: Persian punctuation, Persian/Latin separation, spacing.

### Phase 5 — scientific term format (#15)
- Formatter stage: number–unit spacing, closed percent, UCUM unit case
  (`mL`, `mg/dL`, `mmHg`) — form only, never a digit.
- Rule lint (`tests/style_lint.rs`, `data/style_lint.toml`) enforces the
  style guide over all 854 terminology rules + ASR corrections; 359 targets
  lowercased (INN, anatomy), `BD`→`BID`, `EKG`→`ECG`, ISMP-unsafe
  abbreviations removed; nursing domain set added.

### Packaging — Windows installer
- `sones-setup-<version>-x64.exe` (Inno Setup, unsigned): per-user install
  by default (all-users optional), Start Menu + optional desktop shortcut,
  uninstaller; bundles sones.exe, models, license, notices and example
  config. Built and smoke-tested (silent install → offline transcribe →
  silent uninstall) in CI and attached to releases with SHA-256 checksums.

### Phase 6 — quality assurance and release candidate
- **Windows end-to-end tests** (`tests/e2e_windows.rs`): the real service
  thread, the text pipeline and real `SendInput` typing live into a
  standard EDIT, a RichEdit (`RICHEDIT50W`) control, follow-focus between
  two fields, and password refusal in both target modes. Browser fields are
  a manual check.
- **Style regression corpus** (`tests/data/style_regression_corpus.toml`,
  67 cases: cardiology, endocrine, respiratory, nursing vital signs,
  medication orders, mixed Persian/English) with a test that pins the
  output and independently asserts every number and negation is preserved
  (`tests/style_regression.rs`).
- **Fix:** the repeat cleanup collapsed repeated spelled-out letter names,
  so «سی سی یو» lost a «سی» and was not recognized as `CCU`. Persian
  letter names and single-character tokens are no longer collapsed.
- **Term-format metric** in `scripts/benchmark_asr.py`: annotated expected
  spellings (`term_format`) scored case-sensitively (exact / miswritten /
  missing), an unannotated style-violation count, and filler/repeat
  residue counters. Synthetic set: term-format accuracy 100 % (25/25
  recognized terms), recall 73.5 % (25/34); Phase 4 baseline 65.2 %
  (`docs/benchmark-term-format.md`).
- **Docs:** `docs/real-speech-protocol.md` (consented clinician/nurse
  recordings, no patient data, script, scoring, filler/repeat measurement)
  and `docs/manual-test-checklist.md` (Notepad, Word, browser, EMR-like
  forms, focus switching, password fields, Stop, profiles).
- Version 0.2.0-rc.1.

### Known limitations
- Clinical accuracy on real clinician speech is not measured yet.
- Recognition misses on the synthetic set remain (e.g. `ICU`, `MI` written
  with an ezafe, code-switched `CBC`/`CRP`); they are ASR work.
- Browser and EMR fields are verified manually only.

## [0.1.0]

Initial Windows app: overlay, global hotkey, offline TinyASR, deterministic
medical text pipeline, guarded injection, DPAPI-encrypted recovery,
GPL-3.0-or-later licensing and draft release workflow (M1–M5, #5–#9).
