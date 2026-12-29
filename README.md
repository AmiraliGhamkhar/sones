# sones

Offline Persian/English **medical dictation** for Windows, written entirely in
Rust. Microphone → on-device speech recognition (TinyASR) → deterministic
text pipeline → guarded Windows text injection. The app is not a medical
device.

> **Status (December 2026):** `sones.exe` with no arguments is the real
> Windows app: a small always-on-top round button that never takes focus, a
> global start/stop hotkey (`Ctrl+Alt+Space` by default), live microphone
> capture, on-device TinyASR, the medical text pipeline and guarded
> injection into the window that had focus at Start. Undelivered text is
> DPAPI-encrypted under `%LOCALAPPDATA%\Sones`. Windows CI proves focus
> invariance with real `SendInput` clicks/hotkeys and an end-to-end
> hotkey → dictation → typed-text test. On clean synthetic Persian clinical
> speech the recognizer reaches about 21 % normalized WER
> (`docs/benchmark-fa-medical-synthetic.md`); v0.3.0 adds a reviewed medical
> dictionary and decoder biasing toward it
> (`docs/benchmark-v0.3.0-lexicon-biasing.md`); v0.3.1 measures everything on
> the owner's nursing report forms (`docs/benchmark-v0.3.1-nursing-reports.md`). **Clinical accuracy on real
> clinician speech is not yet measured; review every dictated text before
> clinical use.**

## How to use (Windows)

1. Download the `sones-windows-x64` build (CI artifact or release zip) and
   unzip it anywhere; keep `sones.exe` next to the `models` folder.
2. Run `sones.exe` (no console window opens). A round microphone button
   appears at the top-left; drag it to move it (the position is remembered
   and kept on screen). If it cannot start, a message box says why.
3. Click into the document where the text should go, press
   `Ctrl+Alt+Space` (or click the round button — it never takes the
   cursor away from your field), speak, then press it again. Right-click
   the button for its menu (microphone, untyped text when there is any,
   high contrast, settings file, quit).
   Each finished sentence is typed into the text field that has focus
   while you are still speaking — click another field mid-dictation and
   the next sentence goes there; Stop types only the last, still-open
   sentence.
4. Password fields, Sones' own windows and non-text controls never receive
   text: a sentence that has no valid field waits a few seconds («… جمله
   منتظر یک فیلد متنی است» in the bubble next to the cursor) and is typed
   as soon as you click a text field. If no text field gets focus within
   `injection.pending_hold_ms` (3 s), or the text could not be typed, it is
   **not** typed anywhere else: it is kept as untyped text (encrypted,
   local), the bubble says so, and dictation goes on. The right-click menu
   then shows «کپی متن تایپ‌نشده (n)» (copy, then Ctrl+V in your field),
   «نمایش متن تایپ‌نشده» and «پاک کردن متن تایپ‌نشده…»; the button shows
   the count.

### The round button (rc.4)

The overlay is a single ~56 px round button (scaled with the display),
always on top and never activated, so the caret stays in your field:

- **Left click**: start / stop (same as the hotkey). **Drag**: move it.
- **Right click** (or the menu key / Shift+F10 when it has keyboard focus):
  Persian menu — start/stop, the untyped-text entries (only when there is
  untyped text: copy, show in the bubble, clear in two steps), microphone,
  high contrast, open the settings file, quit. Space/Enter toggle when the button has keyboard focus.
- **Colors**: gray microphone = ready; red with a ring that follows the
  input level = listening (the ring turns amber when the input is too
  quiet or clipping); blue dots = starting/finishing; orange = an error, a
  microphone problem or untyped text waiting, with a count badge.
- Live words, Persian notices and the untyped text you ask to
  see appear in the small bubble next to the text cursor (display only).
- The window's accessible name says the role and current state for screen
  readers.

Settings live in `%APPDATA%\Sones\config.toml` (see `config/default.toml`;
`ui.hotkey`, microphone, overlay position, high contrast).

### Live words next to the cursor (`ui.caret_preview`)

With `caret_preview = true` (default) the live (not yet final) words also
appear in a small bubble right next to the text cursor (caret) of the field
you dictate into, found through `GetGUIThreadInfo` of the foreground
window; applications that expose no Win32 caret get it next to the mouse
pointer. The bubble never takes focus and lets clicks through.

### Supported fields (`injection.allow_apps`, `deny_apps`, `extra_target_classes`)

Standard `Edit`/RichEdit controls are accepted in any application that is
not denied. Other fields (Chrome/Edge/Firefox, Word, the Windows 11
Notepad, WinForms/WPF EMR forms) are accepted when UI Automation reports an
enabled, editable element that is not a password field (`IsPassword`).
`deny_apps` (default: terminals, password managers and credential prompts,
remote-desktop/VM/Citrix viewers, Sones/Hark) always wins; elevated windows
are refused. `extra_target_classes` (default empty) lists extra classes to
treat like a classic edit control; use it only for a specific EMR control
that needs it.

### Editors that need one character at a time (`injection.paced_classes`)

The Windows 11 Notepad editor (`RichEditD2DPT`) typed the last character of
a fast key batch for every key («مممممم» for «می‌کنم»). Classes in
`paced_classes` (default `["RichEditD2DPT"]`) get one character per
`SendInput` call with `paced_delay_ms` (default 10, 0 = off) in between;
other fields are typed as before. Add a class here if another editor repeats
characters.

### English term beside the Persian (`processing.term_style`)

`term_style = "replace"` (default since v0.3.3) writes only the English
term: `آسپرین` → `aspirin`, `نوار قلب` → `ECG`. `"bilingual"` keeps the
dictated Persian words and adds the English term after them:
`فشار خون (BP)`, `آسپرین (aspirin)`; a wrong term match then stays visible
next to the Persian. A user `config.toml` that sets `term_style` keeps its
value. A term whose
source or target carries a number, dose unit or negation (e.g. `دکستروز 5
درصد در آب` → `D5W`) is always written once, in replace style, so the
fidelity guard never sees a dose or negation twice. Because the
Persian always stays in bilingual mode, `enable_context_dependent_terms =
true` is a safe way to get glosses for everyday words such as فشار خون,
قند خون or نبض; with `"replace"` keep it `false`, or those everyday words
are rewritten everywhere.

### Clinical review notice (`processing.review_warnings`)

Since v0.3.4 the caret bubble shows «بازبینی کنید: …» when a finished
sentence has an implausible vital sign («SpO2 7%», «T 50», «PR 8/min»), a
temperature whose number was lost («T3 سانتی‌گراد»), a garbled blood
pressure («بی P-3 روی 85», «BP 85/140») or «CVC» among lab tests (probably
CBC). With `review_negations = true` (default) every negation («ندارد»,
«نداشت», «نشد», «نیست») is noticed too, because the recognizer can turn
«دارد» into «ندارد». **The text is never changed**; the log records only
the kind of flag, never the words.

### Live injection (`injection.mode`)

- `mode = "live"` (default since v0.3.4): each sentence is typed exactly
  once, after it is final, with no Backspace corrections.
- `mode = "streaming"` (opt-in): text of the open sentence is typed into
  the field **while you speak**. A word
  becomes ready once the recognizer has kept it unchanged for
  `injection.stream_stable_ms` (default 1200 ms; the newest word waits twice
  as long, and a word continued by a joined sub-word waits for it). What is
  typed is already processed by the medical pipeline (numbers, units, terms,
  fidelity guard): only the part the pipeline writes the same way with and
  without the words that follow, cut at a word boundary, so a term still
  being spoken waits (e.g. `aspirin` appears as soon as the next
  word is known). **Numbers, doses, units and negations are never typed
  while the sentence is open**: streaming pauses before the first word with
  a digit or a negation cue and that part is typed when the sentence is
  final. When the sentence is committed only the missing rest is typed. The
  sentence is bound to the window + field it started in and that target is
  re-checked before every chunk: if you switch windows or fields
  mid-sentence, typing stops and the rest of the sentence goes to the
  recovery list (the next sentence follows your click). Streaming waits
  while earlier sentences are pending, so text always arrives in order.
- When the recognizer **rewrites words already typed**
  (`injection.stream_correction`): with `"replace"` (default) Sones erases
  with Backspace only the changed tail of the text *it typed itself* in
  that sentence (back to the start of the first changed word) and types the
  final text — only when the same window + field still has focus and is
  still a valid target (not password/denied/elevated), there was no
  keyboard or mouse input since the sentence started, the tail has at most
  `stream_max_backspace` (default 60) characters, contains no digit or
  negation, and no character editors erase differently (emoji, Arabic
  harakat; Persian letters and ZWNJ are fine). If any of these fails,
  nothing is erased: the final words after the common part are typed after
  what is already there (`"append"` always does this). No error message
  either way (logged only). Recovery is used only for real safety refusals
  (window/field changed, password field, denied or elevated app, failed
  injection).
- `mode = "live"`: as soon as the recognizer commits a finished
  sentence (or an utterance boundary arrives with no sentence open), only
  that new segment runs through the medical text pipeline and is typed into
  the target captured at Start, through the same guarded injector
  (revalidation right before typing, clipboard fallback rules, recovery).
  Delivery is **append-only**: typed text is never backspaced or rewritten;
  a later recognizer rewrite of typed words is logged and flagged only.
  Partial (not yet final) text is shown in the overlay and never typed.
  Segments are joined with one space (none before punctuation, no stray
  ZWNJ at the edges) and a sentence without terminal punctuation gets a
  closing `.`; numbers and other protected numeric spans are never changed.
  Stop flushes only the remaining committed text; repeated Stop types
  nothing.
- `mode = "on_stop"`: the previous behavior. Everything is processed and
  typed once, at Stop, into the field focused at Start.

### Where live text goes (`injection.target`)

- `target = "follow_focus"` (default): every sentence is **bound** to the
  window + control that had focus when the sentence *started* (foreground
  and focused HWND, process id, class, and the UI Automation element id, so
  two fields of one browser page are different targets). Immediately
  before `SendInput` that exact target is revalidated; if the user switched
  windows or fields while saying the sentence, nothing is typed into the
  new place — the sentence goes to the recovery list and the overlay says
  the target changed. The binding moves only at a sentence boundary, and
  only to a valid field the user explicitly chose (a real click or key
  after Sones' last delivery); a window that takes focus on its own is
  never followed. Valid targets: writable classic `Edit`/RichEdit controls
  (incl. the Windows 11 Notepad editor) or a configured extra class, or any
  control UI Automation reports as an enabled, keyboard-focusable element
  with a writable ValuePattern or non-read-only TextPattern (browser
  fields, Word, WinForms/WPF forms) in an application allowed by
  `allow_apps`. Never valid: password fields (`ES_PASSWORD`, a non-zero
  `EM_GETPASSWORDCHAR`, or UI Automation `IsPassword`), Sones' own windows,
  applications on `deny_apps` (terminals, password managers, remote-desktop
  / Citrix viewers by default), and elevated windows (UIPI would drop the
  keys). When no valid field was chosen yet, sentences are held in a
  pending queue shown in the overlay and typed, in order, once the user
  clicks a valid field (seen on two consecutive focus checks ≈250 ms
  apart). The first text typed into a field that has not received text
  this dictation has no leading space. Sentences still held after
  `injection.pending_hold_ms` (default 3000 ms; 0 = until Stop), or at Stop,
  go to the recovery list (shown as untyped text, with a notice) and are
  never typed elsewhere. A mechanism failure (SendInput/clipboard) still
  stops live typing for the rest of the dictation; a focus refusal does
  not.
- `target = "locked"`: the previous rule. Only the field focused at Start
  receives text; once a delivery fails (focus moved, control closed), every
  later segment of that dictation goes to the recovery list.

### Recognition quality settings (`[asr]`, `[session]`)

- `profile = "balanced"` (default): beam 4, 2 engine threads.
  `"quality"`: beam 8, one thread per physical CPU core. `"low_end"`:
  beam 2, 1 thread, TinyASR low-CPU mode. `beam`, `threads` and `low_cpu`
  written explicitly override the preset. On the synthetic Persian set,
  beam 8 was not measurably more accurate than beam 4 (20.4 % vs 20.6 %
  normalized WER) and was about 15 % slower, so the default stays at 4
  (`docs/benchmark-asr-config.md`).
- TinyASR always gets a real monotonic clock, so re-decodes are paced by
  their measured time; `decode_rtf` is only a fallback.
- `start_lang = "fa"`: the language assumed first when `app.language`
  allows several.
- `para = "models/tinypar.tpar"`: tinypar adds paragraph/line breaks
  between sentences of long dictations at Stop; it does **not** add
  punctuation (the recognizer does). The app never types these breaks
  (append-only live delivery, and a bare line feed through Unicode
  `SendInput` is not a verified new line), so in live injection mode (the
  default) the model is **not loaded** unless `para_live = true`; it is
  loaded for `--transcribe` and `injection.mode = "on_stop"` when the file
  is present (a missing file is logged and skipped).

### Audio front-end and level meter (`[audio]`)

- `highpass = true` (default): captured audio passes a DC blocker and a
  2nd-order Butterworth high-pass at `highpass_hz = 80` before ASR
  (streaming, filter state kept across chunks; also applied by
  `--transcribe`). It removes a microphone's DC offset, rumble, desk thumps
  and mains hum; the speech band is untouched (1 kHz within 0.5 dB).
- While listening, the round button shows a ring that follows the
  microphone level (RMS dBFS, −60…0). It warns «صدای میکروفون خیلی ضعیف است» when even
  speech stays below −45 dBFS for 4 s, and «صدای میکروفون بیش از حد بلند
  است» for 2 s after the raw input reaches full scale (clipping).
- `[session] silence_fallback_ms = 1200` (was 1600): the session's
  utterance-boundary signal for models without an end-of-turn head.
  TinyASR's own sentence finalization (1.6 s of silence for such models)
  is unchanged; a boundary that arrives before the sentence is committed
  now stays pending and flushes it as soon as it is committed.
- VAD on/off thresholds are not configurable: TinyASR takes them from the
  model file (TZF7 `vad_on`/`vad_off`, default 0.5/0.35) and has no
  override.

## Status

**v0.3.6 — pre-release (2026-12-29).** Code-review fixes, no change to
dictation output: the button's context menu and the caret bubble no longer
alias their window state when Windows re-enters the window procedure, the
audio queue has no `unsafe` code, every remaining `unsafe` block documents
its invariant (enforced by clippy), and a cargo-deny policy covers
dependency changes.

**v0.3.5 — pre-release (2026-12-29).** Spoken numbers written as digits
(«۵۰ و هشت» → 58, «۳۷ و نیم» → 37.5, «۱۱ و دو دهم» → 11.2, «شش واحد» → 6
واحد; times and ambiguous shapes left as dictated), a review notice for
«سی‌سی» heard as 30, and a larger lexicon: 43 ward drugs and about 90
clinical/nursing terms with the spellings and pronunciations nurses use.

**v0.3.4 — pre-release (2026-12-24).** From the first real Windows test:
no more duplicated sentences (default `injection.mode = "live"`), a review
notice for implausible vital signs, lost temperature numbers, garbled blood
pressure, «CVC» among labs and negations (text never changed), 61
real-speech recognizer corrections with variants, and «سایز ۲۰ جی» → `20G`.

**v0.3.3 — pre-release (2026-12-23).** Medical terms are written in English
only by default (`term_style = "replace"`); `sones.exe` opens no console
window (new `sones-cli.exe` for the command line, log file in
`%LOCALAPPDATA%\Sones\logs`, start-up errors in a message box); sentences
with no text field no longer wait until Stop: after 3 s they are kept as
untyped text with a notice and a «کپی متن تایپ‌نشده» menu entry. Not yet
verified on a real Windows desktop.

**v0.3.2 — pre-release (2026-12-22).** Fixes from the owner's admission-report
test: Windows 11 Notepad no longer gets repeated characters
(`injection.paced_classes`, to be confirmed on Windows), «درد قفسه سینه» →
`chest pain`, vital signs in the form notation (`T 36.7`, `SpO2 97%`,
`PR 88/min`, `BP 140/85 mmHg`), and `--transcribe` uses the app's term style.
The release workflow now runs the release approval gate: while it is
blocked, the release is a pre-release marked not approved for distribution.
Measured in `docs/benchmark-2026-12-22-admission-report.md`.

**v0.3.1 — pre-release (2026-12-21).** Safety fixes to the medical lexicon
and decoder biasing found in the v0.3.0 verification («پی او تو» is no longer
typed `SpO2`; unit words are never biased and the guard protects a spoken
number with its unit; lowercase `qd` → `daily`; «زیر پوستی» → `SC` only next
to a drug, dose or injection; biasing never swaps a well-recognized word for a
lexicon term), the owner's decisions of 2026-12-21 («دو بار در روز» → `q12h`,
«روزی یک بار» → `daily`, «سی سی» → `mL` only after a number), the owner's new
dictionary (`data/lexicon/persian_english_medical_dictionary.csv`) and
placement table, and a new primary benchmark built from the owner's nursing
report forms. On synthetic TTS speech: end-to-end WER 13.8 % → 11.1 % with
biasing, medical-term recall 170/258 → 215/258, numbers and negations 100 %
unchanged by biasing and by the text pipeline
(`docs/benchmark-v0.3.1-nursing-reports.md`). Real clinician speech is still
unmeasured; published as a pre-release. The release approval gates in
`packaging/release-approval.toml` (licensing, product, installer tool) are
still `blocked` and `packaging/THIRD-PARTY-NOTICES.txt` is a placeholder. The
release workflow (`.github/workflows/release.yml`) runs the
`packaging/build_windows.py --check-only` gate; while it is blocked, every
draft release is a pre-release marked not approved for distribution. Per-finding status of the production
audit: `docs/phase12-final-production-audit.md`.

**v0.3.0 — pre-release (2026-12-20).** Adds the reviewed medical
dictionary (`data/medical_lexicon.toml`, 313 entries from the owner's
dictionary and nursing templates; review in
`docs/medical-dictionary-review.md`) and decoder-level biasing toward its
spoken clinical terms (`[asr.biasing]`, on by default; numbers and negations
are never biased and are protected by a guard). On synthetic TTS speech the
held-out nursing test set went from 20.6 % to 16.6 % WER and term recall from
35/56 to 44/56 (`docs/benchmark-v0.3.0-lexicon-biasing.md`); real clinician
speech is still unmeasured. Release approval gates (licensing, product,
installer tool) are still open, so this is published as a pre-release.

**v0.2.0-rc.4 — release candidate.** Combines the Step 1–4 safety and
evaluation work with streaming typing bound to the sentence's window (now
with a bounded own-text correction instead of parking diverged sentences),
the single round floating button, the caret bubble for live words and
messages, and bilingual terms checked by the fidelity guard. Unsigned; accuracy on real clinical speech not yet
measured; Citrix/RDP viewers denied by default. Windows
CI runs end-to-end live-dictation tests into a standard EDIT, a RichEdit
control, across two fields (follow-focus) and against password fields
(`tests/e2e_windows.rs`); a 67-case style regression corpus pins the
pipeline output and checks every number and negation
(`tests/style_regression.rs`); the benchmark scores term format against
annotated spellings (`docs/benchmark-term-format.md`). Real-speech
evaluation tooling is built in (`sones eval record|check|run`, dev/test
split by speaker, consent form in `docs/consent-form-fa.md`) but has not
been run yet (`docs/real-speech-protocol.md`);
manual Windows checks are in `docs/manual-test-checklist.md`. Changes by
phase: `CHANGELOG.md`.

**Phase 5 complete — deterministic medical text processing.** `src/processing`
is the Rust port of the verified text-processing behavior of the reference
project [deepgram-fa-speech](https://github.com/AmiraliGhamkhar/deepgram-fa-speech)
(`95c36d6c`): Unicode NFKC + Arabic→Persian glyph normalization, Persian
whitespace/ZWNJ cleanup, configurable digit handling (`processing.digits` =
`ascii`|`persian`|`keep`, value-preserving), safe punctuation/spacing,
numeric-expression protection (doses with routes, ranges, dates, times,
blood pressure incl. Persian "روی" ratios, SpO2/percent, frequency codes and
Persian time-unit durations), negation/fidelity protection, deterministic
overlap-aware terminology rewriting (Aho-Corasick; space/ZWNJ-insensitive)
over 841 categorized rules shipped as `data/corrections.toml`, a final
fidelity guard (digits, dose units, negations), and Persian-English BiDi handling with strict
logical/display/injected separation. Clinical safety is binding: no
diagnosis from measurements, no altered doses/units/negations, `unsafe`
rules never apply, `context_dependent` rules are opt-in, uncertain text is
preserved rather than guessed, every transformation is deterministic and
auditable — pinned by 200+ tests including the ported regression corpus
(29 cases + 21 byte-identical baselines), mixed-script-welding invariants,
adversarial batteries and 17 terminology-domain coverage tests.

**Phase 4 complete — dictation session orchestration.** `src/dictation`
integrates capture + TinyASR into a reliable session controller: an
explicit state machine (Idle → Starting → Listening → Finalizing →
Stopped, plus RecoverableError/FatalError), clear ownership (the ASR
worker thread owns the `!Send` engine session and the bounded
transcript; the controller owns the bounded lock-free capture queue and
joins the worker deterministically on stop), and endpointing that
treats TinyASR's `Eou` as a *signal* — `record`/`signal`/`auto-stop`
(`session.eou_policy`) — with a measured silence fallback (1600 ms =
TinyASR's sentence-finalization silence) applied **only** for models
without an end-of-turn head (auto-detected from the model's tensor
names; verified absent in `en-fa.tzf`). `StopPolicy::Finalize` drains
pending audio before the engine's graceful finish; `Discard` drops it
with explicit counts in the shutdown report. Duplicate commit segments
de-duplicate by (span, text); word order and timestamps are preserved;
the transcript buffer is bounded with flagged truncation; status and
errors are text-free and UI-independent. The **entire dictation
lifecycle runs in automated tests with fake audio and deterministic ASR
event fixtures** (`tests/dictation_lifecycle.rs`, 17 tests, no models
required).

**Phase 6 — safe Windows focus and injection core.** `src/injection` captures
foreground/focused HWNDs before the lab overlay is shown, uses
`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` and `SWP_NOACTIVATE`, revalidates
foreground/control/class before `SendInput`, and never calls
`SetForegroundWindow` in the injection path. Unicode input is planned as
UTF-16 units. Clipboard fallback is sequence-checked, refuses formats without
preservable data, restores from a snapshot when still safe, and reports
restore failures; undelivered text enters an explicit recovery buffer and is
never auto-replayed. Run `sones --injection-lab` on Windows to exercise the
path with synthetic text. The composition core wires injection to
finalized live-session text, and since M2 the default executable runs it
behind the native overlay (`src/app/desktop.rs`). `SendInput` still targets the current input destination;
Win32 cannot make the focus check and input submission atomic, so the code
revalidates immediately before sending and refuses observed focus changes.

**Phase 8 integration foundation.** `src/app/composition.rs` now composes
validated local configuration, the dictation controller, CPAL-compatible
capture, TinyASR/NullEngine factories, the deterministic medical text
pipeline, focus-checked injection, recovery persistence, and a dedicated
non-rendering service loop. Start/Stop are idempotent at the composition
boundary; audio and ASR work stays off the renderer thread. Configurable
microphone name, ASR thread count/low-CPU mode, endpointing, high contrast,
and overlay coordinates are represented in validated local TOML. Recovery
text is stored only after a delivery failure, DPAPI-encrypted for the
current Windows user in `%LOCALAPPDATA%\Sones\recovery.bin` (plaintext
files from earlier builds are migrated and scrubbed), and is never
automatically replayed. Review, explicit clipboard copy (which
replaces clipboard contents), and clear operations are available in the core.
The Windows singleton uses a per-session named mutex. Since M2 the
executable's default startup (`sones.exe` with no arguments on a Windows
`cpal` build) runs this service behind the native floating button
(`src/app/desktop.rs`, `src/ui/overlay.rs`), and Windows CI runs the
end-to-end hotkey → dictation → typed-text tests (`tests/e2e_windows.rs`).
Installer acceptance on clean Windows machines
(`packaging/WINDOWS-TEST-REPORT.md`) has not been run yet.

## Layout

| Path | Purpose |
|---|---|
| `src/app` | desktop entry (`desktop.rs`: overlay + hotkey + service), application composition/service, streaming delivery, graceful shutdown and singleton guard; legacy headless startup in `mod.rs` |
| `src/audio` | capture subsystem: devices, format conversion, mono downmix, resampler, bounded queue, session lifecycle (`--features cpal` for the real host) |
| `src/asr` | TinyASR integration: model assets + validation, one `AsrModels` per process, streaming session per dictation, transcript assembly |
| `src/dictation` | **Phase 4** session controller: explicit state machine, ASR worker thread, endpointing policies, bounded transcript, deterministic test fixtures |
| `src/session` | legacy simple session (Phase 2; superseded by `src/dictation`) |
| `src/processing` | **Phase 5** deterministic medical text pipeline: normalize → cleanup (fillers, repeats, ASR corrections) → terminology (overlap-aware Aho-Corasick, guarded) → format → typography → fidelity guard + negation/numeric protection + BiDi views |
| `data/corrections.toml` | 841 medical terminology rules (835 ported from the reference project, style-fixed per `docs/medical-style-guide.md`, plus a nursing set; audited in `docs/rule-audit-2026-12.md`) |
| `data/style_lint.toml` | Rule-table style lint configuration (`tests/style_lint.rs`, runs in CI) |
| `data/rule_audit_lint.toml` | Rule-audit lint configuration (`tests/rule_audit_lint.rs`, runs in CI): duplicates, conflicts, short targets from everyday words |
| `src/windows` | Win32 entry glue (console control handler) |
| `src/ui` | native Win32 round button (`overlay.rs`, layered per-pixel-alpha `render.rs`, per-monitor DPI `dpi.rs`), caret bubble (`caret.rs`), global hotkey, and the thread-safe snapshot/action mailbox (`floating.rs`) |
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
cargo build --release             # Windows x64: target/release/sones.exe + sones-cli.exe
cargo build --release --features cpal   # + real microphone capture (CPAL/WASAPI)
cargo test
cargo test --all-features
cargo fmt --all --check
cargo clippy --all-targets --all-features --offline -- -D warnings
```

Two executables share one code path (`src/cli.rs`): `sones.exe` is the
desktop app and, in release builds, uses the Windows GUI subsystem (no
console window); its log goes to `%LOCALAPPDATA%\Sones\logs\sones.log`
(moved to `sones.log.1` above 2 MB; no dictated text) and a fatal start-up
error is shown in a message box. `sones-cli.exe` is a console executable
with the same options, for scripts, tests and benchmarks; without arguments
it runs the desktop app with its log on the console. The command-line
examples below use `sones`; on Windows run them with `sones-cli.exe`.

`sones --licenses` prints the third-party inventory; `--version` prints build
info; `--devices` lists microphone input devices (requires the `cpal`
feature; always exits 0). Configuration: `SONES_CONFIG=<path>` or
`%APPDATA%\Sones\config.toml` (`~/.config/sones/config.toml` on Unix); see
`config/default.toml`. The real capture host (CPAL → WASAPI on Windows) is a
default-off cargo feature (`cpal`) so test builds stay host-agnostic.

Models are **not** in this repository (runtime assets, never downloaded at
run time): supply the uncompressed TinyASR files `models/en-fa.tzf` +
`models/silero_vad.onnx` (and `models/tinypar.tpar`, loaded by default when present) from
<https://github.com/dkaraush/tinyasr> at the pinned revision
`8ca4715e57fce38e7e48a3fc2558776dd29b1d53` (the repo ships `.tzf.gz` —
unpack to the uncompressed files the engine loads). CI provisions them
from that revision.

`sones --transcribe <file.wav>` loads the local models once and
transcribes a local WAV recording through a streaming session (offline;
transcript on stdout, text-free measurements on stderr). The text goes through the same medical pipeline settings as the
desktop app (`processing.term_style`, `remove_fillers`).

**Languages:** the codes come from the model file itself — `Models::langs()`
of `en-fa.tzf` reports exactly **`en` and `fa`** (verified, not inferred
from the file name). Persian, English and mixed-language speech are tested
separately (`tests/asr_offline.rs`); the mixed lane exercises the
recognizer's `Language` switching events. Test recordings:
`tests/data/jfk.wav` is the public-domain 1961 JFK inaugural address
(via [ggerganov/whisper.cpp](https://github.com/ggerganov/whisper.cpp)
`samples/`, MIT); optional language-lane assets live in gitignored
`tests/data/lang/`.

## Deterministic text processing (Phase 5)

`src/processing` turns finalized transcript text into clinical text without
ever guessing: normalization, protection and terminology rewriting are pure,
deterministic functions with per-stage timings (`Pipeline::process`), and the
canonical transcript is always the **logical**-order string (`bidi::TranscriptView`
separates logical / display / injected).

* **Normalization** — UAX #15 NFKC (vendored `unicode-normalization`), Arabic
  letterforms → Persian (ي→ی, ك→ک, …), digit glyph policy
  (`processing.digits` = `ascii` (default) | `persian` | `keep`; all
  value-preserving), ZWNJ/ZWJ cleanup that never deletes compound-word
  joiners or joins lines, whitespace-run tightening, punctuation spacing that
  never touches digit contexts ("10 : 00" survives; "تعداد : 3" tightens).
* **Protection** — medical numbers, units (Persian + Latin), doses with
  routes (`500 mg IV`), ranges (`5-10 mg`), dates, times, blood pressure
  (`120/80 mmHg`, `140 روی 90`), SpO2/percent, medication frequency codes
  (`q8h`, `BID`, …) and Persian time-unit durations (`8 ساعت`) are single
  protected spans; negation/fidelity phrases (`ندارد`, `نداشت`, `منفی است`,
  `رد می‌شود`, …) are hard boundaries. Rules can never rewrite inside them.
* **Terminology** — 841 categorized rules (`data/corrections.toml`, ported
  from the reference project, style-fixed in Phase 5, audited in Step 1)
  applied by an Aho-Corasick matcher that finds every candidate, drops
  invalid ones (word boundaries — ZWNJ compounds are one word — protected
  and numeric spans) and then picks non-overlapping winners (longest, then
  priority, then leftmost). Space, ZWNJ and (after non-joining letters) no
  separator are the same separator for matching; ezafe forms (`ِ`, `‌ی`)
  match too. Deterministic conflict resolution. `unsafe` rules **never** apply; `context_dependent` rules are
  opt-in (`processing.enable_context_dependent_terms`, default off).
  Digit-bearing rules require explicit `numeric_in_source` review and
  identical digit sequences on both sides.
* **Fidelity guard** (`src/processing/fidelity.rs`, Step 1) — the last
  stage compares the output with the normalized input: every digit
  sequence, the dose unit after it (by canonical unit from
  `src/processing/units.rs`), every digit identifier (`SpO2`, `q8h`) and
  the number of negation cues (Persian `ندارد`, `نیست`, `نمی‌…`, `عدم`,
  `منفی`, `بدون`, …; English `no`, `not`, `denies`, `negative`, `without`,
  `absent`, `non-…`) must be identical. Otherwise the offending replacement
  (or stage) is reverted for that sentence, falling back to the normalized
  sentence, and the event is logged without transcript text.
* **Formatter** (`src/processing/formatter.rs`) — after terminology, the
  written form of units and fixed symbols only: `5mg` → `5 mg`,
  `98 %` → `98%`, `ml` → `mL`, `mg/dl` → `mg/dL`, `mm Hg` → `mmHg`,
  `spo2` → `SpO2`. Fail-closed: never changes a digit. Rule targets are
  held to `docs/medical-style-guide.md` by a CI lint (`tests/style_lint.rs`).
* **Cleanup** (`src/processing/cleanup.rs`) — before terminology,
  standalone fillers («اِم», «اوم», «ممم», utterance-initial «خب», "um",
  "uh") and adjacent exact word repeats are removed
  (`processing.remove_fillers`, default on), never in or next to a number,
  dose, unit or negation; stable ASR misrecognitions are restored from
  `data/asr_corrections.toml`. After terminology, a typography pass writes
  `، ؛ ؟` after Persian text and fixes Persian/Latin and punctuation spacing
  (ZWNJ-safe, never next to a digit). Evidence and numbers:
  `docs/benchmark-asr-misrecognitions.md`. The corrections table is frozen:
  it changes only with real-speech dev-split evidence logged in
  `data/eval/asr-corrections-changelog.md` (enforced by CI).
* **BiDi** — `to_injected` adds at most one leading RLM/LRM (never RLE/PDF
  embeddings); `to_display` is a simplified deterministic visual-order
  renderer for UBA-naive surfaces (documented; logical order is canonical).

Not ported (by design): cloud STT hints (`data/keyterms*`,
`asr_replacements.yaml`), the Python runtime and `python-bidi`, the
confidence stage, and any LLM/generative rewriting. The one-off YAML→TOML
conversion of the rule table is documented in the file header of
`data/corrections.toml`.

## Offline dependency policy

The build environment cannot reach crates.io. Every dependency is therefore
**vendored as source** in `third_party/` from its official GitHub repository at
an exact tag (or commit, for tinyasr), and wired in with `[patch.crates-io]`
path entries. `cargo build --offline` works with zero network and `Cargo.lock`
is checksum-free and fully reproducible. `scripts/vendor_deps.py` re-creates
`third_party/` from the pins in its `SPECS` list. Dependency rationale (why
each crate is needed) is documented inline in `Cargo.toml`.

## License

Sones is free software: you can redistribute it and/or modify it under the
terms of the **GNU General Public License, version 3 or (at your option) any
later version** (`LICENSE`). This is required because the ASR engine
TinyASR, compiled into the binary, and its models are GPL-3.0-or-later.
Anyone distributing `sones.exe` must also offer the complete corresponding
source. Every release zip contains `LICENSE`, `THIRD_PARTY_NOTICES.txt`
(the output of `sones --licenses`: Silero VAD MIT, the YODAS CC-BY
attribution and all Rust dependencies) and a link to the exact source tag.
This summary is not legal advice.
