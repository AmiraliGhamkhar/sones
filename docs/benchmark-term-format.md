# Term format on the synthetic benchmark (Phase 5, 2026-12-14)

Same 60 synthetic samples and settings as `docs/benchmark-asr-misrecognitions.md`
(beam 4, threads 2, Linux aarch64). The benchmark scorer case-folds, so the
Phase 5 changes do not move WER/CER; they change how the English terms are
written.

| Metric (final text) | After Phase 4 | After Phase 5 |
|---|---|---|
| WER, normalized | 22.2 % | 22.2 % |
| CER, normalized | 17.2 % | 17.2 % |
| Numbers / units kept | 20 / 22 | 20 / 22 |
| Negations kept | 14 / 14 | 14 / 14 |
| Medication names + doses kept | 14 / 16 | 14 / 16 |
| English terms violating the style guide (occurrences) | 10 | **0** |

The 10 Phase 4 violations, in 10 of 60 samples: `Chest` ×2, `Ultrasound` ×2,
`Aspirin` ×2, `Lower limb` ×2 (capitalized common nouns / INN) and `BD` ×2
(owner decision D3: `BID`). After Phase 5 they read `chest`, `ultrasound`,
`aspirin`, `lower limb` and `BID`. No other output changed.

"Violation" here is an ad-hoc count of the same checks the rule lint applies
(`tests/style_lint.rs`): a Title-case word outside the eponym/brand/abbreviation
allowlist, or a banned token. Phase 6 turned both checks into real metrics in
`scripts/benchmark_asr.py` (below).

## Term-format metric (Phase 6, 2026-12-14)

### What is measured

Each synthetic sentence that should produce an English term or abbreviation
now carries a `term_format` annotation in
`benchmarks/fa_medical_synthetic/sentences.toml` (copied into the manifest by
`scripts/gen_fa_tts.py`): the exact written form the style guide requires,
case included. The annotations are the Latin tokens the shipped pipeline
writes for the *correct reference sentence*, reviewed against
`docs/medical-style-guide.md`. 15 of the 30 sentences are annotated with 17
terms, so 34 annotated terms over the 60 samples:

`HR`, `SpO2`, `chest`, `ultrasound`, `BID`, `aspirin`, `ICU`, `MI`, `ECG`,
`ischemic`, `FBS`, `HbA1c`, `diabetes`, `RR`, `lower limb`, `CBC`, `CRP`.

The scorer classifies every annotated term in the final text:

| Class | Meaning |
|---|---|
| `exact` | present as whole tokens with exactly the annotated spelling |
| `miswritten` | present only in another spelling (`Aspirin`, `Spo2`): recognized, but written against the guide |
| `missing` | not present at all: an ASR miss, not a format error (`BD` for `BID` also counts here, since it is a different token) |

and reports, in `aggregate`:

- `term_format_accuracy` = exact / (exact + miswritten): of the terms the
  recognizer produced, the share written correctly. This is the format metric.
- `term_format_recall` = exact / total: also charges recognition misses.
- `term_format_counts`: the raw counts.
- `style_violations` / `samples_with_style_violations`: an unannotated check
  over every Latin word in the output, using `data/style_lint.toml` with the
  same definitions as the rule lint (a banned ISMP token, or a word of one
  ASCII capital plus lowercase letters that is not an allowlisted eponym,
  brand or abbreviation; the first word of an English-only sentence is
  exempt). Per-sample rows store the count only, never the words.

Unit tests: `python3 scripts/test_benchmark_asr.py` (12 tests).

### Results

Same 60 samples, beam 4, threads 2, text pipeline on, Linux aarch64 release
build. The Phase 6 row is a fresh run of the Phase 6 branch; the Phase 4 row
re-scores the stored Phase 4 hypotheses with the new scorer.

| Metric | Phase 4 | Phase 6 |
|---|---|---|
| Term format accuracy (exact / recognized) | 15 / 23 = 65.2 % | **25 / 25 = 100 %** |
| Term format recall (exact / annotated) | 15 / 34 = 44.1 % | 25 / 34 = 73.5 % |
| Miswritten terms | 8 | **0** |
| Missing terms (ASR) | 11 | 9 |
| Style violations (all Latin words) | 10 in 10 samples | **0** |
| WER / CER, normalized | 22.2 % / 17.2 % | 22.2 % / 17.2 % |
| Negations kept | 14 / 14 | 14 / 14 |
| Numbers / units kept | 20 / 22 | 20 / 22 |

The Phase 6 hypotheses are identical to Phase 5's (the Phase 6 cleanup fix
for repeated letter names, such as «سی سی یو» → `CCU`, touches no sentence
in this set). The 9 missing terms are recognition misses, all visible in the
transcripts: `ICU` ×2 (heard as «یه»/«یک»), `MI` ×2 (the recognizer writes
«سکته‌ی قلبی» with an ezafe, which the rule source does not match),
`HbA1c` ×1 (male voice), and `CBC`/`CRP` ×2 each (the code-switched letters
are not recognized). They are ASR work, not format work.

Synthetic TTS speech is a regression baseline, not clinical evidence. The
real-speech protocol (`docs/real-speech-protocol.md`) describes how to
collect consented clinician recordings and score them the same way.
