# Step 3 quick wins — measurements (2026-12-17)

What was measured for the three runtime changes of Step 3, and what the numbers do and do not show.

## Setup

| Item | Value |
|---|---|
| Machine | Linux aarch64 sandbox, 2 vCPU, shared with other jobs while measuring. Wall-clock timings (RTF, first partial, finalization) moved by up to 2× between identical runs, so they are **not** compared across runs below; CPU seconds and accuracy are. |
| Baseline | `main` @ `7555873` (`target/release/sones`, sha256 `d1cccd2a…`) |
| Step 3 | branch `step3-quick-wins` @ `48e4d2c` (sha256 `b99dbd3e…`) |
| Models | tinyasr pin `8ca4715e`: `en-fa.tzf`, `silero_vad.onnx`, `tinypar.tpar` |
| Accuracy set | `benchmarks/fa_medical_synthetic/` (60 TTS samples, 388 reference words), `scripts/benchmark_asr.py`, beam 4, threads 2 — the same lane as `docs/benchmark-fa-medical-synthetic.md` |

The recognizer is deterministic for a given signal: repeated runs of the same binary on the same file gave identical text.

## 1. tinypar off in live mode

Live mode now builds its engine without the paragraph model, which is the same engine as `--transcribe` with `asr.para = ""`. Both arms ran the Step 3 binary, interleaved, 5 repetitions each, on a 72 s Persian dictation (16 synthetic sentences joined with 0.9 s pauses, enough for tinypar to act: ≥ 2 sentences, ≥ 300 characters). Medians:

| | tinypar loaded (old live behaviour) | tinypar off (new live behaviour) |
|---|---|---|
| Process CPU, user + sys | 18.49 s | 18.48 s |
| Peak RSS | 85.7 MB | 83.2 MB |
| Finalization (Stop → final events) | 77 ms | 41 ms |
| Engine events | 164 (includes one whole-session `Replaced`) | 163 (no `Replaced`) |
| Output lines (paragraph/line breaks) | 5 | 1 |

- **CPU:** no measurable difference (< 1 %). tinypar only runs once, at Stop.
- **Latency at Stop:** about 35 ms less per long dictation (median; single runs ranged 45–87 ms vs 40–105 ms on the shared machine).
- **Memory:** about 2.5 MB less.
- **Behaviour:** the whole-session `Replaced` rewrite at Stop is gone, so live delivery no longer has to reconcile a rewrite of words it already typed. This, not CPU, is the main gain.
- On an 11 s single-sentence clip (`tests/data/jfk.wav`) there was no difference: tinypar does nothing below two sentences / 300 characters.

## 2. DC removal + 80 Hz high-pass

### Filter response (unit tests, `src/audio/frontend.rs`)

| Signal | Required | Measured by the tests |
|---|---|---|
| DC offset 0.3 under a 1 kHz tone | removed | residual mean < 0.001, tone level kept |
| 1 kHz | within 0.5 dB | within 0.5 dB (also 300 Hz, 3 kHz, 6 kHz) |
| 50 Hz mains hum | — | below −7 dB |
| 30 Hz | attenuated | below −12 dB (theory for 2nd-order Butterworth at 80 Hz: −17 dB) |
| Chunk size | no effect | output identical (< 1e-6) when split into 97-sample chunks vs one block |

### WER on the synthetic Persian set

| | Baseline (`main`) | Step 3 (DC + HPF 80 Hz) |
|---|---|---|
| Recognizer only, WER normalized | 20.6 % (80 / 388) | **20.6 %** (80 / 388) |
| Recognizer only, CER normalized | 9.4 % | 9.6 % |
| Final text, WER normalized | 22.2 % | 22.9 % |
| Final text, numbers / units kept | 20 / 22 | 20 / 22 |
| Final text, negations kept | 14 / 14 | 14 / 14 |
| Final text, medication + dose kept | 14 / 16 | 14 / 16 |
| Final text, term format exact | 25 / 34 | 25 / 34 |

Only 3 of 60 samples changed, all on the first word «هموگلوبین»: the recognizer wrote «همون گلوبین» or «اما گلوبین» instead of «همو گلوبین». Recognizer-only normalized word errors are unchanged. The final-text difference (+3 word errors) comes from one rule in `data/asr_corrections.toml` (`همو گلوبین` → `هموگلوبین`) whose evidence is exactly these samples (`lab_hb_16_f`, `hba1c_19_m`). The rule was fitted to the old signal's exact output, and the variant «اما گلوبین» was already listed as a known misspelling in `docs/benchmark-fa-medical-synthetic.md`. `asr_corrections.toml` is frozen until the real-speech sets exist (plan Step 4), so no rule was added for the new spellings.

Other corner frequencies (recognizer only / final text, normalized WER): 40 Hz 20.4 % / 22.7 %, 60 Hz 20.6 % / 22.9 %, 100 Hz 20.6 % / 22.4 %. Every change to the signal moves the same fragile word, and no corner frequency is meaningfully better on this set, so the default stays at 80 Hz.

### Degraded copy of the set (DC + hum + rumble)

The synthetic set is clean studio TTS, which is where a high-pass can only be neutral. To check the case the filter is for, the same 60 files were mixed with a DC offset of 0.08, 50 Hz hum (0.03) plus 100 Hz (0.01), and rumble below 40 Hz (peak 0.05). The script that made them is not committed; the recipe is above.

| | Baseline | Step 3 |
|---|---|---|
| Recognizer only, WER normalized | 17.3 % | 17.3 % |
| Final text, WER normalized | 20.1 % | 20.1 % |
| Final text, numbers / units kept | 20 / 22 | 21 / 22 |

Neither arm got worse, and the degraded baseline scored *better* than the clean set. TinyASR's fbank already removes DC per frame and applies pre-emphasis, and its mel filterbank starts at 20 Hz. A few-word swing on this set is within what any small signal change causes. It is not evidence for or against the filter. The filter's value is for real microphones (offset, handling noise, HVAC and mains hum reaching Silero VAD, which sees the raw signal), and that needs the real-speech sets.

## 3. Microphone level meter

The meter needs no benchmark. Per chunk it measures RMS (after the front-end) and the raw peak, with fast attack and a 30 dB/s release. The warning thresholds are −45 dBFS RMS held for 4 s (too quiet) and a raw peak at or above −0.1 dBFS, shown for 2 s (clipping). Cost: one pass over each audio block on the service thread.

## Reproduce

```sh
cargo build --release
python3 scripts/benchmark_asr.py benchmarks/fa_medical_synthetic/manifest.toml \
  --binary target/release/sones --no-processing --out raw.json
python3 scripts/benchmark_asr.py benchmarks/fa_medical_synthetic/manifest.toml \
  --binary target/release/sones --out final.json
# tinypar on/off: run --transcribe on a long recording with SONES_CONFIG
# pointing at a file with and without `[asr] para = ""`.
```
