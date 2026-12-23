# Local ASR benchmark

The benchmark harness is `scripts/benchmark_asr.py`. It runs the built release binary with local WAV files, captures final text in memory only, computes WER/CER and annotation-presence scores, reads decode/RTF/first-partial/finalization counters from the CLI, and samples child CPU/RSS where the OS exposes them. The output report intentionally omits transcripts by default and is written with user-only permissions on Unix.

```sh
python3 scripts/benchmark_asr.py benchmarks/manifest.example.toml \
  --binary target/release/sones-cli \
  --threads 2 --beam 4 --low-cpu \
  --out benchmark-report.json
```

Use `--threads`, `--beam`, `--low-cpu`, and `--decode-rtf` to compare ASR settings. Effective values are recorded in each report. This file-transcription lane does not measure live endpointing policy behavior.

The manifest references only `tests/data/jfk.wav`, a public-domain English speech sample already used by CI. It is suitable only as a smoke/reference check. It contains no Persian, mixed-language, clinical, medical/nursing, medication, dosage, vital-sign, noisy, fast, long, repeated-phrase, or negation recordings. The text-only medical regression corpus is not speech recognition ground truth and must not be used to claim recognition accuracy.

## Primary: nursing report forms (v0.3.1)

`benchmarks/nursing-reports/` is the standard evaluation set: the owner's six nursing report forms (`source.md`), filled with fixed invented values by `scripts/build_nursing_benchmark.py` into 82 utterances (`sentences.toml`: what the nurse says, what Sones must type, terms, numbers, negations), voiced by `scripts/gen_fa_tts.py --set benchmarks/nursing-reports` (164 samples; audio not committed). `scripts/benchmark_asr.py` uses it by default and reports end-to-end WER/CER against the typed reference, recognizer WER, medical-term recall, number accuracy, number/negation fidelity of the text pipeline and RTF; `--compare off.jsonl on.jsonl` checks that biasing changed no number, unit or negation. Results: `docs/benchmark-v0.3.1-nursing-reports.md`.

## Synthetic Persian clinical set

`benchmarks/fa_medical_synthetic/` holds 30 invented Persian clinical sentences with critical-span annotations. `scripts/gen_fa_tts.py` turns them into 60 TTS samples and a manifest. Results and their limits are recorded in `docs/benchmark-fa-medical-synthetic.md`. Synthetic speech is a regression baseline, not clinical evidence.

Scores include orthography-normalized WER/CER (`wer_normalized`) next to the raw figures. `--no-processing` scores the recognizer without the text pipeline, and `--include-text` keeps hypotheses in the report (synthetic data only).

## Adding authorized samples

Do not commit private, patient, clinician, or team recordings. Keep authorized WAV files outside Git and write local TOML manifests that point to them. For each sample, record provenance/authorization, language mix, recording conditions, and an independently checked verbatim reference. Never “correct” the hypothesis to match an expected clinical meaning. Add `medical_terms`, `numbers_units`, `medication_dosages`, `negations`, `english_terms`, and `code_switch_terms` annotation arrays to score phrase preservation. These are exact phrase-presence scores only; they do not establish clinical correctness. Add `term_format` (exact required spellings, case-sensitive; see `docs/benchmark-term-format.md`) to score how English terms are written, and `spoken_disfluencies` (fillers/repeats the speaker was asked to produce) for the filler/repeat residue counters. The protocol for consented real clinician recordings is `docs/real-speech-protocol.md`.

The harness normalizes NFKC, case-folding, and whitespace for WER/CER and phrase checks. CER counts Unicode code points, not grapheme clusters. WER/CER are micro-averaged across all reference words/characters. Annotation scores are micro-averaged item recall; critical categories must also be reviewed sample-by-sample. First-partial timing is sampled when `sones --transcribe` returns a partial batch at its 0.5-second input chunk boundary, so it has up to 500 ms observation granularity. The offline WAV path bypasses the live audio queue; `audio_drops` is therefore `null`, not zero. Queue drops and GUI/audio concurrency require a separate real-device Windows run.

A reproducible report must include the commit, binary hash, model hashes/versions, OS build, CPU model, RAM, power profile, ASR config (beam, threads, low-CPU, endpointing), dataset manifest hash, and command line. Do not compare measurements across different hardware/configurations as if they were equivalent.
