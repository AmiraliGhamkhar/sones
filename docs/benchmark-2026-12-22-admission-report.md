# Benchmark 2026-12-22 — the owner's admission report and the vital-sign notation

**Synthetic speech only** (Microsoft Edge neural TTS, fa-IR Dilara and Farid).
Real clinician speech is still unmeasured (`docs/real-speech-protocol.md`).

## What prompted it

The owner dictated an admission report (the cardiology form of
`benchmarks/nursing-reports/source.md`, items `f6_*`) and sent screenshots:

- **Windows 11 Notepad** received repeated characters («یک کککککککک وو
  ننننننن مممممم … ؟؟؟؟؟؟؟؟؟») while the same dictation in Chrome's address
  bar was correct. Each word arrived as the right number of keys, all with
  the word's last character — the pattern of an editor that reads a batch of
  `VK_PACKET` key events late. Fix: `injection.paced_classes` (default
  `RichEditD2DPT`) sends one character per `SendInput` call with
  `paced_delay_ms` (10 ms) in between. Unit-tested with the mock platform;
  **still to be confirmed on Windows 11** (`docs/manual-test-checklist.md` §1).
- **Word** received the text, with recognition errors and «درد قفسه سینه
  (chest)» instead of `chest pain`.

The same text was then synthesized (22 sentences × 2 voices) and run through
v0.3.1 on Linux: end-to-end WER 10.1 %, 28 of 34 numbers right, every
negation kept, but the vital-sign line was badly recognized (below).

## Text-layer changes measured here

- «درد قفسه سینه» → `chest pain` (new rule; was «درد chest»).
- Vital signs in the form notation after their label (`src/processing/context.rs`,
  `docs/medical-style-guide.md` §6): `T 36.7`, `SpO2 97%`, `PR 88/min`,
  `BP 140/85`, «میلی‌متر جیوه» → `mmHg`.
- `--transcribe` uses the app's `term_style`; the benchmark script pins
  `--term-style replace` (the style of the references).
- The benchmark's own number check (`scripts/benchmark_asr.py`) now also
  reads «میلی‌متر جیوه» written with a ZWNJ as `mmHg`.

## Results (nursing-reports, 164 samples, biasing on, beam 4, 2 threads)

Both binaries ran on the same regenerated audio and were scored against the
same (updated) references. The recognizer output is identical (0 of 164
samples differ); 12 final texts differ, all through the changes above.

| | v0.3.1 (`main` 95ce7e3) | this change |
|---|---|---|
| WER, typed (end-to-end) | 13.2 % | **11.6 %** |
| CER, typed | 5.9 % | **5.0 %** |
| WER, recognizer | 10.8 % | 10.8 % |
| Medical-term recall | 213/258 | 213/258 |
| Number accuracy | 101/126 | 101/126 |
| Pipeline number / negation fidelity | 100 % / 100 % | 100 % / 100 % |
| RTF | 0.31 | 0.31 |

(Host: aarch64 Linux sandbox, 2 CPUs. The v0.3.1 report's 11.1 % was
scored against the old references, which kept «۱۴۰ روی ۸۵ میلی متر جیوه» and
«درد chest»; it is not comparable with this table.)

## Recognition errors that remain (not fixed here)

These are errors of the recognizer, not of the text pipeline. The project's
rules forbid fixing them in text without real-speech evidence
(`data/asr_corrections.toml` is frozen; numbers and negations are never
biased or rewritten):

| Said | Recognized (examples) | Effect |
|---|---|---|
| «تی ۳۶ ممیز ۷ درجه» | «T3 میز 7 درجه», «TC و شش مومیز 7», «پی 36.7», «طی 36.9» | the temperature value is split or lost |
| «اس پی او تو ۹۷ درصد» | «از پی او تو 90 و 7 درصد» | `SpO2` not written (the «پی او تو» = PO2 rule keeps it as dictated), 97 split into 90 و 7 |
| «۵۸ ساله», «۱۳۰» | «50 و هشت», «100 و 30» | number split into words |
| «سی بی سی» | «30 بیسی» | `CBC` lost, a number appears |
| «ایسکمی میوکارد», «بد ساید آپ» | «ایست کمی میوکارت», «بدساید آب» | term misspelled |

What would fix them: the real-speech evaluation (`docs/real-speech-protocol.md`)
to collect dev-split evidence for corrections, and recognizer work on spoken
decimals. Until then every number in the vital-sign line must be checked by
the nurse before saving.
