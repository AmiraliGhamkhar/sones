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
allowlist, or a banned token. A proper term-format metric in
`scripts/benchmark_asr.py` with annotated expected spellings is Phase 6 work.
