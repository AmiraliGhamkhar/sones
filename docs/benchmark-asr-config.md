# ASR configuration benchmark: beam 4 vs 8 (Phase 3), 2026-12-14

Same synthetic set and scoring as `docs/benchmark-fa-medical-synthetic.md`
(30 invented Persian clinical sentences × 2 Edge neural TTS voices, 60
samples, `scripts/benchmark_asr.py`). **Synthetic speech: a regression
signal, not clinical validation.**

| Item | Value |
|---|---|
| Binary | `sones --transcribe`, Phase 3 branch, Linux aarch64 (Neoverse-V2, 2 vCPU), release build without LTO |
| Models | tinyasr pin `8ca4715e`: `en-fa.tzf`, `silero_vad.onnx`, `tinypar.tpar` (loaded; no effect on these single-sentence samples) |
| Fixed | threads 2, low_cpu off, real monotonic clock |

## Results

| Metric | beam 4, recognizer only | beam 8, recognizer only | beam 4, final text | beam 8, final text |
|---|---|---|---|---|
| WER, normalized | 20.6 % | **20.4 %** | **24.5 %** | 24.7 % |
| CER, normalized | 9.4 % | 9.4 % | 15.1 % | 15.8 % |
| WER, raw | 40.7 % | 40.7 % | 38.9 % | 39.4 % |
| Numbers / units kept | 14 / 22 | 14 / 22 | 20 / 22 | 20 / 22 |
| Negations kept | 14 / 14 | 14 / 14 | 14 / 14 | 14 / 14 |
| Medication names + doses kept | 15 / 16 | 15 / 16 | 13 / 16 | 13 / 16 |
| Mean RTF | 0.168 | 0.193 | 0.168 | 0.194 |
| Mean finalization | 122 ms | 133 ms | 121 ms | 134 ms |
| Peak RSS | 90 MB | 90 MB | 90 MB | 90 MB |

Beam 8 changed one word in 388 on the recognizer output and nothing in the
number, negation or dose rows, at about 15 % more decode time. **Decision:
the default (`profile = "balanced"`) keeps beam 4**; `profile = "quality"`
(beam 8) stays available for fast machines and real-speech evaluation,
where the difference may be larger than on clean TTS.

## Not measured here

- **Silence fallback 1200 vs 1600 ms.** `--transcribe` feeds a file
  through the engine directly; the session's silence fallback lives in the
  live dictation controller and only fires when no audio frames reach the
  engine for that long (a running microphone keeps delivering frames), so
  this harness cannot measure it. TinyASR's own sentence finalization
  (1.6 s of silence for models without an end-of-turn head) is unaffected
  by this setting.
- **Speed on Windows x64.** RTF above is from a 2-vCPU ARM sandbox.
- **beam 12, real clinician speech, noise.** Still open.

## Reproduce

```sh
cargo build --release
python3 scripts/benchmark_asr.py benchmarks/fa_medical_synthetic/manifest.toml \
  --binary target/release/sones --beam 4 --no-processing --out b4.json
python3 scripts/benchmark_asr.py benchmarks/fa_medical_synthetic/manifest.toml \
  --binary target/release/sones --beam 8 --no-processing --out b8.json
# drop --no-processing for the final-text columns
```
