# Changelog

All notable changes to sones. Versions follow [SemVer](https://semver.org/);
the format follows [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

## [0.2.0-rc.4] — 2026-12-19

### Streaming: bounded own-text correction instead of recovery
- When a sentence's final text no longer continues what was typed while
  speaking, Sones no longer parks the whole sentence in recovery (rc.3 typed
  nothing more). New `injection.stream_correction = "replace" | "append"`
  (default `"replace"`) and `injection.stream_max_backspace` (default 60,
  0..500; 0 = never erase).
- `"replace"`: the common prefix (characters, cut back to the start of a
  word) stays; only the diverged tail **of the text Sones typed in this
  sentence** is erased with Backspace (`send_backspaces`,
  `Injector::erase`, revalidated right before), then the final rest is
  typed. Only when the same window + control is still focused and valid
  (not password/denied/elevated), no keyboard/mouse input was seen since
  the sentence's first chunk (sampled before every chunk and at the
  commit), the tail is within the cap, holds no digit or negation, and has
  an unambiguous Backspace count (BMP text; Persian letters and ZWNJ are one
  press; emoji, combining marks, ZWJ and controls are refused). A held
  Shift/Ctrl/Alt/Win key also prevents erasing.
- Otherwise (and always with `"append"`) nothing is erased: the final
  words after the common prefix are typed after the existing text. No
  error message in either case (logged only); the «streamed text changed»
  message is gone. Recovery remains only for real safety refusals: window
  or field changed, password field, denied app, elevated window, injection
  failure.
- Numbers, doses, units and negations are never typed while a sentence is
  open: streaming stops before the first word with a digit or a negation
  cue (`hold_clinical`), so Backspace can never touch them. The fidelity
  guard is unchanged; `data/asr_corrections.toml` is unchanged.

### Single round floating button
- The 380×172 panel is replaced by a ~56 px round button (scaled with the
  display DPI; window region is a circle), top-most, `WS_EX_NOACTIVATE` +
  `MA_NOACTIVATE`, so clicking it never moves the caret out of the target
  field. Left click = start/stop; drag = move (saved as
  `ui.position_x/y`, kept on the monitor's work area); right click (or the
  menu key / Shift+F10) = Persian menu: microphone, recovery texts (show,
  copy all, clear all in two steps), high contrast, open the settings file
  (when it exists), quit. Space/Enter toggle when the button has keyboard
  focus; the hotkey is unchanged.
- States: gray microphone (ready), red with an input-level ring
  (listening; amber ring for too-quiet/clipping), blue dots (starting /
  finalizing), orange with a count badge (error, microphone problem, or
  texts in recovery / waiting for a field).
- Live words, Persian error messages (8 s), the waiting-sentence notice and
  recovery texts on request are shown in the caret bubble (display only).
- Accessible window name «Sones – دکمهٔ دیکته: <state>» updated with the
  state. `UiSnapshot` gains `recovery_count` (no text); `UiAction` is
  unchanged.

### CI
- `tests/asr_offline.rs` `memory_and_runtime_measurements`: the debug-build
  decode bound is 40× real time (Windows runners measured 25.8–27× in debug
  with no ASR change, which kept main red); optimized builds keep 25×.

### Known limits
- Unsigned installer (SmartScreen warning). Accuracy on real clinical
  speech is still not measured. Citrix/RDP viewers denied by default.
- Input detection uses `GetLastInputInfo`: any mouse movement counts as
  input (then Sones appends instead of erasing), and input within 250 ms
  after Sones' own keystrokes cannot be told apart from them.

## [0.2.0-rc.3] — 2026-12-18

First release candidate that contains both the Step 1–4 safety and
evaluation work (main) and the rc.2 features (streaming typing, caret
bubble, bilingual terms), which rc.2 shipped from a side branch. The rc.2
features were reworked where they collided with the safety rules:

### rc.2 features merged into main (with safety changes)
- **Streaming typing is append-only again.** `injection.mode = "streaming"`
  (default) types the open sentence while you speak, but never sends
  Backspace: what is typed is the *processed* text (numbers, units, terms,
  fidelity guard), and only the part the pipeline gives identically with
  and without the words that follow (cut at a word boundary; the newest
  word waits). At the sentence's commit only the missing rest is typed. If
  the final sentence no longer continues what was typed, nothing is erased
  and the full sentence goes to the recovery list with a message. The
  Backspace path (`send_backspaces`, `Injector::erase`) was removed.
- **Streaming obeys window binding (Step 2).** A streamed sentence is bound
  to the window + control fixed when it started (follow_focus) or at Start
  (locked); that target is revalidated before every chunk. On a mismatch
  typing stops for that sentence and the rest goes to recovery; even an
  explicit click mid-sentence never moves it. A sentence with no valid,
  explicitly chosen target is not streamed (held as in live mode). Password
  (UI Automation `IsPassword` too), denied-app and elevated targets are
  never typed into.
- **Bilingual terms pass the fidelity guard.** `processing.term_style =
  "bilingual"` (default) writes «فشار خون (BP)», «آسپرین (aspirin)». A pair
  whose source or target carries a number, dose unit or negation cue is
  written in replace style instead (writing both would duplicate the dose or
  negation and the guard would revert it). The guard's selective revert now
  judges the bilingual text itself. ASR-misrecognition fixes always replace;
  `data/asr_corrections.toml` is unchanged (freeze test passes).
- **Caret bubble** (`ui.caret_preview = true`): display-only preview of the
  words still being recognized; it never injects text and its window class
  is one of Sones' own (never a target).
- `injection.extra_target_classes` is kept but defaults to empty: browsers,
  Word and Windows 11 Notepad are reached through UI Automation (which
  reports password fields) instead of class names that skip that check.
- tinypar stays off in live/streaming mode; the DC blocker + 80 Hz
  high-pass stay on.
- Version 0.2.0-rc.3. Still unsigned; accuracy on real clinical speech not
  yet measured; Citrix/RDP viewers denied by default.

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

### Step 2 — window binding, UI Automation password guard, wider safe targets
- **Window binding.** Every sentence is bound to the window + control that
  had focus when it started (foreground HWND, focused HWND, process id,
  class, and the UI Automation element runtime id). Before typing, the
  target is revalidated; if the user switched windows or fields meanwhile,
  nothing is typed into the new place — the sentence is held in recovery,
  logged, and the overlay says the target changed.
- `follow_focus` re-binds only at a sentence boundary and only to a valid
  target the user explicitly chose (real click / key after Sones' last
  delivery, via `GetLastInputInfo`); windows that steal focus are never
  followed. Behaviour change: a field clicked *mid-sentence* no longer
  receives that sentence (it goes to recovery); the next one goes there.
- **Password guard:** UI Automation `IsPassword` is checked in addition to
  `ES_PASSWORD` and `EM_GETPASSWORDCHAR` (now for every edit-like class,
  e.g. WinForms); password fields are always refused.
- **Wider safe targets:** controls that are not classic EDIT/RichEdit are
  accepted when UI Automation reports an enabled, keyboard-focusable
  element with a writable ValuePattern or a non-read-only TextPattern —
  browser fields (Chrome/Edge/Firefox), Word, the Windows 11 Notepad
  (`RichEditD2DPT`, also accepted by class), WinForms/WPF forms. Delivery is
  still Unicode `SendInput`.
- New `[injection] allow_apps` (default `["*"]`) and `deny_apps` (default:
  terminals/shells, password managers and credential prompts,
  remote-desktop/VM/remote-support viewers incl. Citrix, Sones/Hark).
  Elevated (higher-integrity) targets are refused (UIPI would drop keys).
- Windows CI: WinForms form in another process via UI Automation (field
  accepted, password refused, shell host denied by default); mid-sentence
  window switch held in recovery; focus change without input not followed;
  follow-focus re-bind after a real mouse click.

### Step 1 — text safety bundle
- **Overlap-aware matcher** (`src/processing/fst.rs`): Aho-Corasick
  (vendored `aho-corasick` 1.1.4) finds every candidate. Invalid ones (word
  boundaries, protected and numeric spans) are dropped *before*
  non-overlapping winners are chosen (longest, then priority, then
  leftmost). Fixes terms hidden behind a letter-name prefix
  (`برای اف بی اس` → `برای FBS`). Terminology runs ~7x faster per sentence.
- **Separator canonicalization**: space ≡ ZWNJ when matching; a glued
  spelling also matches after a non-joining letter; ezafe forms (`ِ`, `ٔ`,
  `‌ی`, glued `ی` after `ا`/`و`) match, and the marker is dropped for Latin
  targets. ZWNJ-only rules now match space-separated speech.
- **Rule audit** (`docs/rule-audit-2026-12.md`): 14 wrong rules removed
  (`Joint حیف`, `مفصل حیف`, `V/S فوتیدار`, the conflicting
  `نرمال‌سالین` → NS, DS/MD/MN/HR/IV/MI/RR from everyday words, …).
  10 targets corrected (`کراتین` → creatine, never Cr; DS, AC, HC, Ax, Ab,
  DW, HL, ID spelled out). AM/PM made opt-in. `ان اس` → NS added. New CI lint
  `tests/rule_audit_lint.rs`. SC kept (owner exception).
- **Fidelity guard** (`src/processing/fidelity.rs`): the last stage checks
  digits, dose units, digit identifiers and negation cues against the
  normalized input. On a difference it reverts the offending replacement
  (or stage) for that sentence, falling back to the normalized sentence,
  and logs the event without text. Rules that would change their own
  source's numbers or negations are refused at load.
- **Negation** (`src/processing/negation.rs`): English cues (`no`, `not`,
  `denies`, `negative`, `without`, `absent`, `non-…`, `…n't`) and the Persian
  `ن`/`نمی` verb forms, `عدم`, `نه` are protected and counted.
- **Shared units** (`src/processing/units.rs`): one lexicon (canonical id,
  Latin and Persian spoken forms) for numeric protection, the formatter and
  the guard.

### Step 3 — quick wins
- **tinypar off in live mode.** Live injection never types paragraph
  breaks, so `injection.mode = "live"` (the default) no longer loads or runs
  the tinypar paragraph model: no model load, no committed-word copies, no
  whole-session `Replaced` rewrite at Stop. New `asr.para_live = false`
  opts back in. `--transcribe` (file mode) and `on_stop` mode still load it
  when `asr.para` names a file. Measured on a 72 s dictation: CPU unchanged,
  Stop finalization about 35 ms faster, 2.5 MB less memory, no `Replaced`
  event (`docs/benchmark-step3-quick-wins.md`).
- **Audio front-end.** New `src/audio/frontend.rs`: DC blocker + 2nd-order
  Butterworth high-pass (default 80 Hz), streaming with state kept across
  chunks, applied to captured audio after the capture queue and before ASR,
  and to `--transcribe` input. `[audio] highpass = true`,
  `highpass_hz = 80.0` (20–300). Unit tests: DC removed, 1 kHz within
  0.5 dB, 30 Hz attenuated by more than 12 dB, chunking-invariant.
  Synthetic Persian set: recognizer-only normalized WER unchanged (20.6 %);
  final text 22.2 % → 22.9 % (3 words on one sample word, caused by a frozen
  `asr_corrections` rule fitted to the old exact output; details in the
  measurement doc).
- **Microphone level meter.** RMS/peak dBFS per chunk; the overlay header
  shows a level bar while listening and warns when input stays below
  −45 dBFS for 4 s (too quiet) or the raw input clips. `UiSnapshot` gains
  `input_level_db` / `input_warning`.
- `--transcribe` stats line now also reports `front-end:` and `tinypar:`.
- Removed the committed `scripts/__pycache__/*.pyc`; `.gitignore` covers
  `*.pyc` / `*.pyo` / `__pycache__/` and a `models` symlink.

## [0.2.0-rc.2] — 2026-12-15

Released from the `feat/caret-live-bilingual` branch (not main); merged
into main with the changes listed under 0.2.0-rc.3.

### Live words at the caret, streaming typing, bilingual terms
- `injection.mode = "streaming"` (new default): words are typed into the
  focused field while the user speaks, once a word has been stable for
  `injection.stream_stable_ms` (default 600 ms). When the recogniser revises
  recent words, only the changed tail is corrected with Backspace. This
  replaces the Phase 1 append-only guarantee for streaming mode; `"live"`
  (sentence by sentence, append-only) and `"on_stop"` remain available.
- `ui.caret_preview = true`: a small bubble next to the text caret (mouse
  cursor as fallback) shows the words still being recognised.
- `processing.term_style = "bilingual"` (new default): scientific terms are
  written as Persian with the English term beside it, e.g. «آسپرین (aspirin)»;
  `"replace"` keeps the previous behaviour.
- `injection.extra_target_classes`: Chrome, Firefox, Word and WordPad
  editors are accepted as typing targets by default.
- Not yet verified on real Windows hardware.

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
