# Step 1 benchmark: text safety bundle (2026-12-17)

Before = `main` at 7555873. After = branch `step1-safety-bundle`. Both were built in release mode (LTO off, codegen-units 16) on the same Linux aarch64 sandbox (2 vCPU) and run back to back. The ASR output is identical in both, because Step 1 changes only the text pipeline. So the 60 raw synthetic hypotheses (beam 4, threads 2, `processing.enabled = false`) were recorded once and run through both pipelines.

## Synthetic Persian clinical set (60 TTS samples, `benchmarks/fa_medical_synthetic`)

| Metric (final text) | Before | After |
|---|---|---|
| WER, normalized | 22.2 % | 22.2 % |
| CER | 20.0 % | 20.0 % |
| Medical terms kept | 23 / 38 | 23 / 38 |
| Numbers / units kept | 20 / 22 | 20 / 22 |
| Medication names + doses kept | 14 / 16 | 14 / 16 |
| Negations kept | 14 / 14 | 14 / 14 |
| Term format: exact / miswritten / missing | 25 / 0 / 9 (73.5 %) | 25 / 0 / 9 (73.5 %) |
| Style violations | 0 | 0 |
| Outputs that changed | — | 0 of 60 |

The set is small and only contains spellings the old matcher already handled, so its numbers do not move.

## Rule coverage in context (2,040 generated sentences)

Every default-applied rule source of the old table was placed in context in three ways: `بیمار با X در بخش بستری است`, `برای X اقدام شد` (the letter-name prefix bug), and with its ZWNJ and spaces swapped. The 96 regression-corpus inputs were also run.

| | Before | After |
|---|---|---|
| Sentences where no rule fired | 417 | 27 |
| Outputs that changed | — | 454 of 2,040 (0 of 96 regression inputs) |

All 27 remaining sentences hold rules that the audit removed or made opt-in (`docs/rule-audit-2026-12.md`). The changes include:

- ZWNJ spellings that now match (about 330);
- space spellings of ZWNJ-only rules that now match (about 45);
- `برای …` sentences that now match (77; `برای اف بی اس` → `برای FBS`);
- the rest are the audit's intended changes (`DW` → `distilled water`, `PM` no longer written for «بعد از ظهر», …).

## Speed (µs per sentence, release, mean of 2 runs)

| Input | Stage | Before | After |
|---|---|---|---|
| Regression + synthetic corpus (96) | full `Pipeline::process` | 96 | 50 |
| | terminology `apply` | 63.5 | 8.7 |
| Rule-in-context corpus (2,040) | full `Pipeline::process` | 91 | 49 |
| | terminology `apply` | 57 | 8.6 |
| One 128 KB line (all 2,040 joined) | full `Pipeline::process` | 248 ms | 220 ms |
| | terminology `apply` | 196 ms | 15.7 ms |

The pipeline time now includes the fidelity guard. The guard's fast path is one signature comparison per text. Its slow path re-runs one sentence stage by stage. It ran 0 times on the synthetic set, the regression corpus and the 2,040-sentence corpus.
