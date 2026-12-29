# Changelog

All notable changes to sones. Versions follow [SemVer](https://semver.org/);
the format follows [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

## [0.3.6] — 2026-12-29

Pre-release. Not approved for distribution: the release approval gate
(`packaging/release-approval.toml`) is still blocked on licensing. Checked
with the test suite and Windows CI only; not yet tried by hand on a Windows
desktop. Dictation output is unchanged from 0.3.5.

### Changed
- Every `unsafe` block in the library (Win32 calls in injection, UI,
  single-instance and console code) now carries a `// SAFETY:` comment with
  the invariant it relies on, and `clippy::undocumented_unsafe_blocks` is
  enabled for the library so CI rejects new undocumented blocks. Comments
  only; no code change.
- The Windows integration tests (`tests/*_windows.rs`) follow the same rule:
  `// SAFETY:` comments on their 82 unsafe blocks and the lint enabled.
- `deny.toml`: a cargo-deny policy for dependency changes (RustSec
  advisories, allowed licences, duplicate versions, vendored sources only).
  Run on 2026-12-29: advisories, bans, licences and sources all pass.

### Fixed
- Button and caret bubble windows: their state is reached through a checked
  `RefCell` instead of a raw `&mut`. Win32 re-enters the window procedure
  (the context menu's modal loop dispatches timer and paint messages;
  `SetWindowPos` and `ReleaseCapture` send messages), which made two live
  `&mut` to the same state (undefined behaviour; the menu command could act
  on a stale state). A re-entrant message that finds the state busy now gets
  default handling. Behaviour is otherwise unchanged.
- Audio queue: sample slots are now atomics, so the queue has no `unsafe`
  code and no `unsafe impl Sync`. Its safe API could previously cause a data
  race (undefined behaviour) if two threads pushed at once; the app never
  did, but nothing prevented it. Audio data and ordering are unchanged.

## [0.3.5] — 2026-12-29

Pre-release. Not approved for distribution: the release approval gate
(`packaging/release-approval.toml`) is still blocked on licensing. Checked
with synthetic speech and the test suite only; not yet tested on Windows or
measured on real speech.

### Added
- **Spoken numbers written as digits** (normalize stage, exact conversion
  only, never a guess): «۵۰ و هشت ساله» → 58, «۹۰ و ۷ درصد» → 97, «۳۷ و نیم
  درجه» → 37.5, «دو و نیم میلی‌گرم» → 2.5, «۱۱ و دو دهم» → 11.2, «شش واحد» →
  6 واحد, «صد و بیست روی هشتاد» → 120 روی 80, «هزار و دویست» → 1200, «ده
  هزار» → 10000, with colloquial forms («یه», «چار», «هف», «هش», «هشصد»…).
  Each part of a compound must fill a smaller place than the one before; a
  time («ساعت ۸ و نیم», «۲۰ و ۵ دقیقه») is never joined; a lone number word
  becomes digits only before a dose/measurement unit (time units excluded,
  so «هر دو ساعت» → q2h still works); the lone word «نه» (also "no") is never
  read as 9; two numbers side by side are never merged.
- **Review notice «۱۲۰۰ ۳۰»**: the recognizer hears the unit «سی‌سی» as 30;
  two numbers side by side with a 30 second are flagged (text unchanged).
- **Ward drug vocabulary** (medical lexicon 0.3.5): 43 common ward drugs
  (مورفین, انوکساپارین, فوروزماید, ونکومایسین, سفتریاکسون, پنتوپرازول,
  دگزامتازون, نوراپی نفرین …). The decoder is biased toward the usual Persian
  spelling, and 23 other spellings nurses use («مرفین», «فورزماید»,
  «وانکومایسین», «دکسامتازون», «سفتریاکسن» …) are written as that spelling.
  Drug names stay Persian, as in the owner's reports.
- **Clinical, medical and nursing vocabulary** (lexicon 0.3.5): about 90
  signs, symptoms, procedures, devices and nursing-care terms with the
  spellings and pronunciations nurses use («دیسپنی» → دیس پنه, «هایپوکسی» →
  هیپوکسی, «هماچوری» → هماتوری, «هایپوتنشن» → هیپوتانسیون, «ونتیلاتر» →
  ونتیلاتور, «انتوباسیون» → اینتوباسیون, «چست تیوپ» → چست تیوب …). A term an
  existing rule already writes in English («سوند» → catheter) keeps that.

## [0.3.4] — 2026-12-24

Pre-release. Not approved for distribution: the release approval gate
(`packaging/release-approval.toml`) is still blocked on licensing. Built
from the first real Windows test (Word); not yet re-tested on Windows.

### Fixed
- **No more duplicated sentences** (first real Windows test, Word): in
  streaming mode, when the words typed while speaking changed at the end and
  could not be erased safely (tail over `stream_max_backspace`, or any
  keyboard/mouse input), the final words were appended after the wrong ones,
  so the field held both versions. Now nothing more is typed: the final
  sentence is kept as untyped text and a notice asks for a review.

### Added
- **Real-speech corrections** from the first Windows session (test1): 61
  recognizer spellings with their variants are restored before terminology —
  آنژین ناپایدار, آنژیوکت, ISBAR, SpO2 («اسپیوتو», «سپیوتو»…), میوکارد,
  تورگور پوستی, مخاط دهان, نوروواسکولار, مردمک‌ها, تیروئید, OOB («بیمار او بی
  با کمک»), فلبیت, سرم, عارضه دارویی, علائم حیاتی, پرشدگی مویرگی, ترشحات,
  آپاندکتومی, Bed Side Up, IV-Line, ویزیت. Evidence:
  `data/eval/reports/eval-dev-*.md`; regression cases in
  `tests/real_speech_test1.rs`.
- **Clinical review notice** (`processing.review_warnings`,
  `review_negations`, both on by default): the caret bubble asks for a
  review when a finished sentence has an implausible vital sign («SpO2 7%»),
  a lost temperature number («T3 سانتی‌گراد»), a garbled blood pressure
  («بی P-3 روی 85»), «CVC» among lab tests, or a negation. Text is never
  changed; the log records only the flag kinds.
- «سایز ۲۰ جی/چی» → `20G` (catheter gauge, 14–26 only, after «سایز»).

### Changed
- `injection.mode` default `"streaming"` → `"live"`: each sentence is typed
  once, when final, with no Backspace corrections. Streaming stays opt-in;
  a `config.toml` that sets `mode` keeps its value.
- `injection.stream_stable_ms` default 600 → 1200 ms (fewer corrections).
- Log lines for streamed corrections include the streamed and final lengths
  (no transcript text).

## [0.3.3] — 2026-12-23

Pre-release. Not approved for distribution: the release approval gate
(`packaging/release-approval.toml`) is still blocked on licensing, product,
installer tool and notices. Not yet verified on a real Windows desktop.

### Changed
- **Medical terms are written in English only by default**:
  `processing.term_style` now defaults to `"replace"` («آسپرین» →
  `aspirin`, «نوار قلب» → `ECG`) instead of `"bilingual"`
  («آسپرین (aspirin)»). A user `config.toml` that sets `term_style` keeps
  its value; `"bilingual"` is still available. Numbers, doses, units and
  negations are unchanged (same fidelity tests in both styles).
- **Dictation no longer looks stuck when no text field has focus.**
  `follow_focus` held sentences until Stop; now they wait
  `injection.pending_hold_ms` (default 3000 ms; 0 = until Stop). A text
  field focused in time still gets them, in order; otherwise they are
  **not typed anywhere else**: they are kept as untyped text (same
  DPAPI-encrypted local store), the bubble next to the cursor says so,
  and the next sentences are typed normally.
- **Simpler menu for untyped text.** The «متن‌های بازیابی» submenu is gone.
  Only when there is untyped text, the right-click menu shows, right after
  Start/Stop: «کپی متن تایپ‌نشده (n)», «نمایش متن تایپ‌نشده» and «پاک کردن
  متن تایپ‌نشده…» (two steps). Copying confirms in the bubble («… کپی شد؛
  در فیلد مقصد Ctrl+V بزنید»). Notices name the copy entry instead of
  «بخش بازیابی».
- **No console (CMD) window when Sones starts.** `sones.exe` release builds
  use the Windows GUI subsystem. Its log goes to
  `%LOCALAPPDATA%\Sones\logs\sones.log` (moved to `sones.log.1` above
  2 MB; no dictated text), and a fatal start-up error (bad config, missing
  model, …) is shown in a Persian message box instead of vanishing.
- New console executable **`sones-cli.exe`** with the same options
  (`--version`, `--transcribe`, `--devices`, `--licenses`, `eval`, …) for
  scripts, tests and benchmarks; without arguments it runs the desktop app
  with its log on the console. `sones.exe` still accepts the options (it
  attaches to the parent console), but a shell does not wait for a windowed
  executable, so scripts use `sones-cli.exe`. The zip and the installer
  ship both; CI, the release workflow and the installer smoke test use
  `sones-cli.exe` and check that `sones.exe` is a GUI-subsystem executable.

## [0.3.2] — 2026-12-22

Pre-release. Not approved for distribution: the release approval gate
(`packaging/release-approval.toml`) is still blocked on licensing, product,
installer tool and notices; the release workflow marks the draft
accordingly.

### Fixed (owner's admission-report test, 2026-12-22)
- **Windows 11 Notepad typed repeated characters** («مممممم» for «می‌کنم»,
  «کککک», «؟؟؟؟») while the same dictation was correct in Chrome. Most
  likely cause: that editor (`RichEditD2DPT`) reads a fast batch of
  `VK_PACKET` key events late and types the batch's last character for
  every key. New `[injection] paced_classes = ["RichEditD2DPT"]` and
  `paced_delay_ms = 10`: those controls get one character per `SendInput`
  call with a pause in between (still revalidated at least every 64
  events). Unit-tested with the mock platform; not yet verified on Windows
  (`docs/manual-test-checklist.md`).
- «درد قفسه سینه» is typed `chest pain` (was «درد chest»: the rule
  «قفسه سینه» → `chest` won). New rule in `data/corrections.toml` (846).
- Vital signs take the form notation after their label
  (`src/processing/context.rs`, `docs/medical-style-guide.md` §6):
  `T 36.7`, `SpO2 97%`, `PR 88/min` (`RR`, `HR`), `BP 140/85`, and
  «میلی‌متر جیوه» after a number → `mmHg`. Numbers are untouched; the
  fidelity guard now reads «a روی b» and `a/b` as the same value, and
  «در دقیقه» right after a number is the unit `/min`. A bare «درجه», number
  words and «۲۰ گیج» stay as dictated.
- `sones --transcribe` uses the app's `processing.term_style` and
  `remove_fillers` (it always wrote replace style before), so it shows what
  the desktop app types. `scripts/benchmark_asr.py` gains `--term-style`
  (default `replace`, the style of the `typed` references).
  `tests/nursing_benchmark.rs` also checks every number and negation in
  bilingual style.
- Benchmark references (`benchmarks/nursing-reports/sentences.toml`,
  `scripts/build_nursing_benchmark.py`) and the style regression corpus
  follow the new notation.
- Measured in `docs/benchmark-2026-12-22-admission-report.md`: on the same
  audio, end-to-end WER 13.2 % → 11.6 %, recognizer output unchanged, number
  and negation fidelity 100 %. The recognition errors on the vital-sign line
  («T3 میز 7», «از پی او تو 90 و 7») are listed there and are not fixed in
  text (frozen corrections; numbers are never rewritten).

### Release process
- `.github/workflows/release.yml` runs the release approval gate
  (`packaging/build_windows.py --check-only`) before building. While a gate
  is open (today: licensing, product, installer tool, notices, dependency
  review, asset manifest) the build still runs, but the draft release is
  always a pre-release and its notes start with «NOT APPROVED FOR
  DISTRIBUTION» and the gate's reason; the job summary shows the gate result.

### Documentation
- `docs/phase12-final-production-audit.md`: status table at the top giving
  the current state of every finding (C-01, H-03, H-04, M-01, M-02 resolved;
  C-02, H-02, H-05, H-06, M-03, M-04, L-01 open) with evidence, and a note
  that the pre-release workflow does not run the release approval gate.
  The original 2026-12-11 audit text is kept unchanged.
- `docs/phase10-test-and-benchmark-report.md`: marked as partly superseded,
  pointing to the synthetic benchmarks and the phase 12 status table.
- README: the Phase 6 / Phase 8 paragraphs and the `src/app` / `src/ui`
  layout rows no longer say the executable is not connected to the
  production core and overlay; the v0.3.1 status names the open release
  gates.

## [0.3.1] — 2026-12-21

Pre-release. Medical lexicon and decoder-biasing safety fixes from the v0.3.0
verification, the owner's decisions of 2026-12-21, the owner's new dictionary,
and a new primary benchmark built from the owner's nursing report forms.

### Fixed (verification of v0.3.0)
- **«پی او تو» is no longer typed `SpO2`.** It is PO2, a blood-gas value
  («گازهای خون شریانی پی او تو ۶۰» was typed «ABG SpO2 60»). It is now typed
  as dictated (a keep rule also stops «پی او» → `PO` from splitting it).
  «اس پی او تو» → `SpO2` is unchanged.
- **Unit words are never biased.** «میلی اکی والان», «سوسپانسیون», «شیاف»,
  «ویال» left the bias phrases; the lexicon build drops, and
  `Lexicon::validate` refuses, any bias phrase containing a unit word. The
  decoder guard (`protected_signature`) also compares every spoken unit with
  the number said before it: «بیست میلی گرم» can never become «بیست میلی اکی
  والان».
- **Lowercase `qd` → `daily`**, like `QD` and `q.d.`.
- **«زیر پوستی» / «زیرجلدی» → `SC` only next to a drug, dose or injection**
  (new stage `src/processing/context.rs`, after terminology): «آمفیزم زیر
  پوستی» and «خونریزی زیر پوستی ندارد» stay Persian. The bare «زیرجلدی» /
  «زیر جلدی» → `SC` rules were removed from `data/corrections.toml`.
- **Biasing never replaces a well-recognized ordinary word with a lexicon
  term.** A biased change must be a near-spelling of what the plain search
  heard (at most 40 % of the letters changed): «فلویید ندارد» is never turned
  into «فلبیت ندارد» (the v0.3.0 unit test asserted the opposite).
- **«جوراب واریس»** (a template term the forms write in Persian) is kept whole
  instead of «جوراب varicose veins».
- The benchmark scorer behind the v0.3.0 numbers is now in the repository
  (`scripts/score_synthetic.py`); it reproduces them exactly.

### Changed (owner decisions, 2026-12-21)
- «دو بار در روز», «دوبار در روز», «دو نوبت در روز» → `q12h` (was `BID`);
  typed or spelled BID («بی آی دی», `b.i.d.`) stays `BID`.
- «روزی یکبار», «روزی یک بار» → `daily`.
- «سی سی» → `mL` only as a unit right after a number («۵ سی سی» → `5 mL`,
  the number untouched); elsewhere as dictated («سی سی یو» → `CCU`).
- «ناشتا» and «پس از» stay Persian; `PT`, `PE`, `RR`, `Ca`, `SR` are left as
  dictated.
- **Placement policy** (`data/lexicon/placement.csv`): the decoder is biased
  only toward rare or loanword clinical terms; frequencies with numbers and
  unit words are text-layer only (the committed sentence); common words and
  negations are never biased. Removed from the bias phrases by it: «در مواقع
  لزوم», «به هنگام نیاز», «آنمی», «سدیم», «سوفل».

### Added
- The owner's dictionary `data/lexicon/persian_english_medical_dictionary.csv`
  (575 rows, 280 concepts, UTF-8) is a source of the lexicon build: concept
  list and preferred Persian terms, Arabic ي / ى / ك normalized, 17
  duplicates dropped, cross-checked against `medical_dictionary.csv`
  (same concepts). `data/medical_lexicon.toml` regenerated (version
  `0.3.1+2026-12-21`; 313 entries, 305 bias forms) and passes `--check`.
- **Primary benchmark: the owner's nursing report forms**
  (`benchmarks/nursing-reports/`: `source.md`, generated `sentences.toml`
  and `manifest.toml`; 82 utterances × 2 TTS voices; audio regenerated, not
  committed). `scripts/build_nursing_benchmark.py`; `tests/nursing_benchmark.rs`
  proves perfect speech types the reference with every number and negation
  kept. `scripts/benchmark_asr.py` uses it by default and adds end-to-end
  WER/CER, medical-term recall, number accuracy, pipeline number/negation
  fidelity, `--compare` (bias fidelity), `--cache`/`--max-seconds` resume.
  Results: `docs/benchmark-v0.3.1-nursing-reports.md` (synthetic voices only).
- `sones --transcribe <wav> --json` prints the recognizer text and the final
  text on one line (benchmarks).

### Floating button: premium look, same behavior
- **Sharp on high-DPI displays.** The app is Per-Monitor DPI aware v2
  (`src/ui/dpi.rs`; falls back to system awareness on older Windows). The
  button and the caret bubble are drawn at the real scale instead of being
  bitmap-stretched; moving the button to a monitor with another scale
  resizes it (`WM_DPICHANGED`). Saved positions are physical pixels now;
  an old position is pulled back on screen as before.
- **Anti-aliased round button.** A layered window with per-pixel alpha
  (`UpdateLayeredWindow`) replaces the circular window region and GDI
  ellipses: smooth edge, transparent (click-through) corners. Drawing is
  platform independent and unit-tested (`src/ui/render.rs`), redrawn only
  when the frame changes; one reusable bitmap, no new dependency.
- **Colors (135°, top-left → bottom-right).** Ready: `#A78BFA` → `#8B5CF6`
  → `#2563EB`, border `#1E2433`, soft top sheen, white microphone. Hover
  +10 % lighter, pressed 14 % darker with a slightly smaller glyph (a drag
  shows no pressed face). Listening: red `#EF4444` → `#C62828` with the
  real input-level ring (amber `#FFB74D` on low input or clipping).
  Starting/finalizing: indigo `#4F46E5` → `#312E81` with dots. Alert:
  orange `#F57C00` → `#D84315` with the count badge. High contrast is
  unchanged (flat colors, yellow border, now 2 px, 3 px on hover).
- Unchanged: no-activate model (`WS_EX_NOACTIVATE`, `MA_NOACTIVATE`,
  `SWP_NOACTIVATE`), topmost, click/drag/hotkey/menu, accessible name,
  audio, ASR, text processing, injection and recovery.

## [0.3.0] — 2026-12-20

### Medical dictionary (`data/medical_lexicon.toml`)
- 313 entries generated by `scripts/build_medical_lexicon.py` from the
  owner's dictionary (`data/lexicon/medical_dictionary.csv`, 282 concepts,
  1,557 rows) and nursing templates (`data/lexicon/nursing_templates_fa.txt`);
  `--check` fails when the TOML is stale. 220 spoken forms and 48 written
  variants are rewritten; 315 phrases feed the decoder bias.
- Reviewed before use (`docs/medical-dictionary-review.md`): 23 variants
  that map to two concepts are never rewritten (qd/once daily, PT, PE, RR,
  SR, Ca, GU, CXR, «سی سی», «پس از» …); «دو بار در روز» removed from q12h
  (conflicts with BID), «ناشتا» removed from before meals (it means
  fasting), SaO2 is not SpO2, subtypes (STEMI, DM1/DM2, FT4 …) are not
  synonyms, `PR` = pulse rate (templates), not rectal; ISMP forms are never
  an output; 4 duplicate concepts merged; 243 exclusions, each with its
  reason. The CSV is the source (the PDF has a q12h typo «هر ۲۱ ساعت»).
- Text layer: `src/processing/lexicon.rs`; existing rules keep their
  decisions; nothing with a digit, number word or negation is rewritten.

### Decoder biasing (`[asr.biasing]`, on by default)
- Beam search prefers the lexicon's spoken clinical phrases when the audio
  supports them (`src/asr/bias.rs`; small hook in the vendored tinyasr,
  `third_party/tinyasr/PATCHES.md`). Defaults: `weight = 0.8`,
  `completion = 1.5`, `max_boost = 6.0`, `max_blank_prob = 0.95`,
  `min_token_logp = -6.0`, `guard = true`. Needs beam ≥ 2 (greedy and
  streaming partials are never biased). Gated off silence; the guard keeps
  the unbiased words when biasing would change numbers, units, digit
  identifiers or negations.
- Measured on synthetic TTS only (`docs/benchmark-v0.3.0-lexicon-biasing.md`):
  nursing test WER 20.6 % → 16.6 %, term recall 35/56 → 44/56; anti set
  unchanged (1.2 %); older 60-sample set 22.4 % → 19.0 %; low_end (beam 2)
  20.6 % → 17.9 %; RTF 0.17 → 0.21; sentence-end latency unchanged
  (~25 ms); silence and noise produce no text.

### Behaviour changes
- Spoken letter spellings type the term alone: «سی بی سی» → `CBC` (no
  bilingual gloss).
- The rule loader lets a reviewed rule rewrite a protected frequency code
  when neither side has a digit: `qd` → `daily`, `qod` → `every other day`,
  `SQ` → `SC`.
- Persian terms the dictionary maps to English are written in English
  («انسولین» → `insulin`, «پنومونی» → `pneumonia`); the style regression
  corpus and one `processing_cleanup` assertion were updated accordingly.
  Lint allowlists extended for the reviewed outputs.

### Known limitations
- «سی بی سی» is sometimes recognized as «۳۰ بی ۳۰»; the guard does not
  change numbers, so this stays uncorrected.
- Accuracy on real clinician speech is still not measured.

### CI
- `tests/asr_bias.rs` (real models, three decoder configurations) is
  release-only: unoptimized it takes over 100 s per test. Ignored in debug
  builds with every assertion unchanged; CI runs it with
  `cargo test --release --all-features --test asr_bias`.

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
