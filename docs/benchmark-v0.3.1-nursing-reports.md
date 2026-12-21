# Benchmark v0.3.1 — nursing report forms (primary benchmark)

**Synthetic speech only.** Every number below comes from two Microsoft Edge
neural TTS voices (fa-IR Dilara, fa-IR Farid) reading invented sentences.
TTS speech is cleaner and more regular than a nurse at a bedside; real
clinician speech is still unmeasured (`docs/real-speech-protocol.md`). Use
these figures to compare versions and settings, not as clinical accuracy.

## The set

`benchmarks/nursing-reports/` is the standard evaluation set from v0.3.1 on
(owner decision, 2026-12-21). It is built from the owner's six nursing report
forms (`source.md`: admission, shift handover, during stay, discharge, OR
checklist, completed orthopedic sample):

- `scripts/build_nursing_benchmark.py` fills every blank with fixed, invented
  values (no patient data) and writes `sentences.toml`: 82 utterances, each
  with `text` (what the nurse says: «سی بی سی», «۱۲۰ روی ۸۰», «۳۷ ممیز ۸
  درجه»), `typed` (what Sones must type: the style guide and the owner
  decisions, ASCII digits), `terms` (258 clinical terms over both voices),
  `numbers` (126) and `negations`. Doses, units, frequencies and negations
  are included on purpose («هپارین ۵۰۰۰ واحد زیر پوستی دو بار در روز»,
  «۱۰۰۰ سی سی», «انوکساپارین ۴۰ میلی‌گرم زیر پوستی روزی یک بار», «فلبیت و
  قرمزی ندارد», «آمفیزم زیر پوستی ندارد», «خونریزی زیر پوستی»).
  `--check` fails when the file is stale; each item's template must occur in
  `source.md`.
- `scripts/gen_fa_tts.py --set benchmarks/nursing-reports` synthesizes both
  voices (164 samples, 1,250 s of audio, 16 kHz mono) and writes
  `manifest.toml`. The audio is **not** committed (gitignored); anyone can
  regenerate it.
- `tests/nursing_benchmark.rs` (CI) proves that with a perfect recognizer the
  text pipeline types exactly `typed` for all 82 sentences and keeps every
  number, unit and negation. So the end-to-end errors below are recognition
  errors, not pipeline errors.

The older sets stay as secondary benchmarks: `benchmarks/fa_nursing_synthetic`
(v0.3.0 lexicon-biasing set, dev/test/anti splits) and
`benchmarks/fa_medical_synthetic` (Phase 3 clinical set).

## How to reproduce

```sh
python3 scripts/build_nursing_benchmark.py --check
pip install edge-tts && python3 scripts/gen_fa_tts.py --set benchmarks/nursing-reports
cargo build --release
python3 scripts/benchmark_asr.py benchmarks/nursing-reports/manifest.toml \
    --binary target/release/sones --biasing off --cache off.jsonl --out off.json
python3 scripts/benchmark_asr.py benchmarks/nursing-reports/manifest.toml \
    --binary target/release/sones --biasing on --cache on.jsonl --out on.json
python3 scripts/benchmark_asr.py --compare off.jsonl on.jsonl      # bias fidelity
python3 scripts/score_synthetic.py benchmarks/fa_nursing_synthetic/manifest.toml off-old.jsonl on-old.jsonl
```

`--max-seconds` stops a long run and the same `--cache` resumes it. The
v0.3.0 binary has no `--transcribe --json`; run it with `--no-json` (no
recognizer text, so no pipeline fidelity column). The numbers in
`aggregate.end_to_end` of the report are the ones in the tables.

Metrics (`scripts/benchmark_asr.py`):

- **WER / CER (typed)**: final text against `typed`, after orthographic
  normalization (NFKC, Arabic → Persian letters, Persian digits → ASCII,
  ZWNJ and punctuation ignored; numbers like `37.8` kept whole).
- **WER (recognizer)**: the recognizer's committed text against `text`.
- **Term recall**: `terms` found in the final text as whole tokens.
- **Number accuracy**: reference numbers found in the final text.
- **Pipeline number / negation fidelity**: share of samples whose final text
  has exactly the numbers (with their units) and negation cues of the
  recognizer's text. Must be 100 %.
- **Bias fidelity** (`--compare`): share of samples whose recognizer text
  with biasing on has exactly the numbers, units and negations of the run
  with biasing off. Must be 100 %.
- **RTF**: decode time / audio time over all samples.

## Results (2026-12-21)

Host: aarch64 Linux sandbox, 2 logical CPUs; `beam 4`, `threads 2`,
`decode_rtf 0.1`, default configuration otherwise. v0.3.1 = this release's
code; v0.3.0 = `main` at 272b6ff (v0.3.0 plus UI-only changes: recognizer,
lexicon and text pipeline identical to the tag). Linux builds; RTF is not
comparable with a Windows PC. v0.3.0 is scored against the v0.3.1 references,
so the owner's 2026-12-21 decisions (`q12h`, `daily`) count against it where
it typed `BID` / «روزی یک بار».

| nursing-reports, 164 samples | v0.3.0 off | v0.3.0 on | v0.3.1 off | **v0.3.1 on** |
|---|---|---|---|---|
| WER, typed (end-to-end) | 13.3 % | 10.7 % | 13.8 % | **11.1 %** |
| CER, typed | 6.6 % | 4.9 % | 6.5 % | **4.6 %** |
| WER, recognizer | – | – | 13.0 % | **10.9 %** |
| Medical-term recall | 170/258 (65.9 %) | 214/258 (82.9 %) | 170/258 (65.9 %) | **215/258 (83.3 %)** |
| Number accuracy | 99/126 (78.6 %) | 99/126 | 99/126 | **99/126 (78.6 %)** |
| Pipeline number fidelity | – | – | 100 % | **100 %** |
| Pipeline negation fidelity | – | – | 100 % | **100 %** |
| Bias fidelity, numbers / negations | | 100 % / 100 % | | **100 % / 100 %** (46 samples changed by biasing) |
| RTF | 0.258 | 0.306 | 0.255 | **0.308** |

Silence and noise: 10 s of digital silence and 10 s each of white, pink and
brown noise produce **no text**, biasing on and off (v0.3.1).

Reading the table:

- 18 of the 164 final texts differ between v0.3.0 and v0.3.1 (biasing on).
- Biasing is worth 2.7 WER points end to end and lifts term recall from 66 %
  to 83 %, at about 20 % more decode time. Biasing changed no number, unit
  or negation in any sample, and the text pipeline changed none either.
- v0.3.1 is 0.4 WER points behind v0.3.0 (on). Almost all of it is one
  deliberate safety fix: the recognizer hears «اس پی او تو» as «از پی او
  تو» in 10 of the 164 samples; v0.3.0 typed `SpO2` from the misheard «پی او تو»
  (which is PO2, a blood-gas value), v0.3.1 keeps it as dictated. The owner's
  other decisions gain on this set: «دو بار در روز» → `q12h` (v0.3.0 typed
  `BID`), «روزی یک بار» → `daily`, «آمفیزم زیر پوستی» and «خونریزی زیر پوستی»
  stay Persian (v0.3.0 typed `SC`), «جوراب واریس» stays whole.
- Number accuracy (78.6 %) is a recognition limit, not a pipeline one: the
  recognizer splits spoken numbers («۱۳۰» → «۱۰۰ و ۳۰»), reads «سی سی» as
  «۳۰», and «تی ۳۶ ممیز ۸» as «تیسی و شش مومیز هشت». The guard never lets
  biasing or the pipeline touch them.

### Secondary: v0.3.0 lexicon-biasing set (recognizer level)

`benchmarks/fa_nursing_synthetic` (56 samples), `--no-processing`, scored
with `scripts/score_synthetic.py` (the scorer of
`docs/benchmark-v0.3.0-lexicon-biasing.md`, now in the repository; it
reproduces that document's numbers exactly from the v0.3.0 runs).

| Split | v0.3.0 off → on | v0.3.1 off → on |
|---|---|---|
| test WER | 20.6 % → 16.6 % | 20.6 % → 18.2 % |
| test term recall | 35/56 → 44/56 | 35/56 → 42/56 |
| dev WER | 20.1 % → 10.1 % | 20.1 % → 10.8 % |
| anti-context WER | 1.2 % → 1.2 % | 1.2 % → 1.2 % |

Two samples changed between the versions, both because the v0.3.1 guard
refuses a biased word that is not a near-spelling of what was heard:
`ivline_d03_f` («فلویید ندارد» is no longer turned into «فلبیت ندارد»: the
owner's required fix, and the guard keeps the whole unbiased sentence) and
`imaging_t09_f` («هم آرایی» → «ام آر آی» needs 43 % of the letters changed, over
the 40 % limit). The limit was not tuned on these test sentences.
