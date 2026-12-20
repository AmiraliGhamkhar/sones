# Benchmark: medical lexicon + decoder biasing (v0.3.0, 2026-12-20)

**Read with this caveat first: all audio is synthetic.** Two clean Microsoft
Edge neural TTS voices, no noise, no accents, no hesitation, no real clinician
speaking style. The scoring used our own evaluation script (described below),
not an external benchmark. These numbers are a regression baseline and show
the direction of the change; they are **not** clinical validation. Accuracy on
real clinician speech is still unmeasured.

## What changed

- `data/medical_lexicon.toml` (313 entries, generated from the owner's
  dictionary and nursing templates; review in `docs/medical-dictionary-review.md`).
- Text layer: 220 spoken forms and 48 written variants rewritten to the
  approved output (`src/processing/lexicon.rs`).
- Decoder: beam-search biasing toward 315 spoken clinical phrases
  (`src/asr/bias.rs` + a small hook in the vendored tinyasr,
  `third_party/tinyasr/PATCHES.md`). Shipped config `[asr.biasing]`:
  `enabled = true`, `weight = 0.8`, `completion = 1.5`, `max_boost = 6.0`,
  `max_blank_prob = 0.95`, `min_token_logp = -6.0`, `guard = true`.
  Greedy decoding (beam 1, streaming partials) is never biased. The guard
  replaces a biased result with the unbiased one if it changes numbers,
  units, digit identifiers or negations.

## Method

| Item | Value |
|---|---|
| Nursing set | `benchmarks/fa_nursing_synthetic`: 28 invented sentences from the owner's nursing-report templates × 2 voices (`fa-IR-DilaraNeural`, `fa-IR-FaridNeural`) = 56 samples, 16 kHz mono (`scripts/gen_fa_tts.py --set benchmarks/fa_nursing_synthetic`; audio not committed). |
| Splits | **dev** 12 sentences (24 samples): used to tune the weights. **test** 12 sentences (24 samples): reported only, never tuned on. **anti** 4 sentences without any lexicon term (8 samples): biasing must not hurt them. |
| Older set | `benchmarks/fa_medical_synthetic` (30 sentences × 2 voices = 60 samples), not used for tuning. |
| Binary | release build of this branch, Linux aarch64 sandbox, 2 vCPU, `sones --transcribe`, beam 4, threads 2 (low_end: beam 2). |
| Models | tinyasr pin `8ca4715e` (`en-fa.tzf`, `silero_vad.onnx`, `tinypar.tpar`). |
| Scoring | Own script: NFKC, Persian digits → ASCII, yeh/kaf unified, ZWNJ → space, diacritics and punctuation removed (except `.`/`/` between digits), lowercase. WER/CER by edit distance. **Term recall** = the annotated spoken term appears as whole tokens in the hypothesis. Recognizer output is scored with the text pipeline off (the references are written as spoken), so WER measures recognition, not formatting. |

## Results (recognizer output, beam 4)

| Set | WER off → on | Term recall off → on |
|---|---|---|
| Nursing **test** (held out) | **20.6 % → 16.6 %** | **35/56 → 44/56** |
| Nursing dev (tuned on) | 20.1 % → 10.1 % | 29/56 → 48/56 |
| Anti set (no lexicon terms) | 1.2 % → 1.2 % | — |
| Older 60-sample set | 22.4 % → 19.0 % | 28/38 → 33/38 |
| Nursing test, **low_end** (beam 2) | 20.6 % → 17.9 % | 35/56 → 41/56 |

Final text (pipeline on): written-term format on the nursing set (term typed
exactly as the style guide writes it, e.g. `CBC`, `SpO2`, `IV-Line`) went from
28/44 to 35/44 (test 18/24 → 20/24).

The dev gain is larger than the test gain because the weights were tuned on
dev; the **test** row is the honest number.

## Speed and safety

| Item | Off | On |
|---|---|---|
| RTF (dedicated timing run, beam 4, 2 threads) | 0.17 | 0.21 |
| Sentence-end latency | ~25 ms | ~25 ms (unchanged) |
| Silence, white noise, mains hum, clicks, voiced babble | no text | no text (`tests/asr_bias.rs`, also with 2.5× stronger weights and the guard off) |
| Numbers / negations | — | the guard keeps the unbiased words whenever biasing would change them |

RTF rises because, when a bias bonus reaches a kept hypothesis, the plain
search also runs so the guard can compare the two. In the per-sample
evaluation runs (which include model loading noise) the mean RTF was
0.22 → 0.25.

## Known misses

- «سی بی سی» is sometimes heard as «۳۰ بی ۳۰»: the recognizer turns the
  letter name «سی» into the number 30. The guard refuses biased results that
  change numbers, so this is not corrected. Saying «شمارش کامل خون» avoids it.
- Biasing cannot add a word the acoustic model never proposes; very rare
  spellings still fail.

## Reproduce

```
python3 scripts/gen_fa_tts.py --set benchmarks/fa_nursing_synthetic
python3 scripts/benchmark_asr.py benchmarks/fa_nursing_synthetic/manifest.toml \
    --no-processing --biasing off        # then --biasing on
```

`scripts/benchmark_asr.py` uses its own (slightly different) normalization,
so its WER values can differ by a few tenths from the table above.
