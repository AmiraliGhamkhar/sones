# Real-speech evaluation protocol

**Status: Step 4 (2026-12-17). Tooling ready, not yet run.** Every accuracy
number published for sones so far comes from synthetic TTS speech
(`docs/benchmark-fa-medical-synthetic.md`, `docs/benchmark-term-format.md`).
This protocol measures the app on **real clinician and nurse voices**
without ever handling patient data. Until it has been run and reported,
sones must be described as *not clinically validated*.

The tooling is built into `sones-cli.exe` (the console executable next to
`sones.exe`; the commands below call it `sones`):

| Command | What it does |
|---|---|
| `sones eval splits` | Shows which speaker codes are dev / test and the sentence counts. |
| `sones eval sheet` | Writes a printable, right-to-left reading sheet for one speaker. |
| `sones eval record` | Records one prompt at a time (16 kHz mono WAV) and writes the manifest. |
| `sones eval check` | Validates the manifest and every WAV file. |
| `sones eval run` | Runs ASR + the text pipeline offline over one split and writes a Markdown + JSON report. |

Everything runs offline on the Windows PC. Reports and console output carry
sample ids, counts, rates and timings only — never a transcript, a
reference sentence or audio.

## 1. Principles

1. **No patient data, ever.** Speakers read only the invented sentences of
   `data/eval/script.tsv`. No real names, dates of birth, file numbers,
   addresses, phone numbers or free dictation about real patients. A
   recording with anything off-script that could identify a person is
   re-recorded (`r`) or deleted, never edited.
2. **Informed, written consent** from every speaker before recording, on
   the Persian form `docs/consent-form-fa.md` (§3).
3. **Recordings stay out of Git** and off shared/cloud drives. The default
   folder is `%USERPROFILE%\sones-eval\`; `sones eval record` refuses a
   folder inside a Git working tree. The repository only ever holds the
   script, the tools and aggregate results.
4. **Dev for tuning, test for reporting.** Every speaker belongs to exactly
   one split and reads only that split's sentences (§2). Rules and settings
   (in particular `data/asr_corrections.toml`) are tuned on **dev only**.
   The **test** split is run **once per release** and reported as it is.
5. **References are checked by a second person** against the audio of every
   sample flagged in a report, and are never "corrected" to match what the
   app produced.
6. **Report the limits** with the numbers: speaker count, roles, devices,
   rooms, and that the sentences were read, not spontaneous.

## 2. What is in the repository

| File | Content |
|---|---|
| `data/eval/script.tsv` | 200 invented sentences: vital signs, medication orders with doses/routes/frequencies, units, negations, labs, nursing terms, abbreviations from the style guide, and 30 general (non-medical) Persian sentences. Columns: id, category, tags, split, verbatim text, expected style-guide terms, negation cues. |
| `data/eval/controls.tsv` | Negative controls recorded once per session: 60 s silence, 60 s room noise, 30 s coughing / throat clearing / keyboard, and a short non-medical paragraph. |
| `data/eval/medical_terms.txt` | The style-guide term lexicon used for term recall / precision and hallucination checks. |
| `data/eval/asr-corrections-changelog.md` | The freeze log of `data/asr_corrections.toml` (§9). |
| `docs/consent-form-fa.md` | The Persian consent form. |

**The split.** Sentences are dealt to dev or test by a stable hash, ~50/50
inside every category (99 dev / 101 test). Speakers are split by code in
**pairs**: `S01`+`S02`, `S03`+`S04`, … — one of each pair is dev, the other
test (run `sones eval splits` to see which). A dev speaker reads the dev
sentences, a test speaker the test sentences, so the test set never shares a
voice or a sentence with anything used for tuning. CI pins the split
(`tests/eval_split.rs`); it never changes once recordings exist.

## 3. Before the first session (once)

1. **Install** the release build (installer from the GitHub release; the
   default per-user install puts `sones.exe`, `sones-cli.exe` and `models\` in
   `%LOCALAPPDATA%\Programs\Sones\`). Open **Windows Terminal / PowerShell**
   (Windows Terminal shows Persian text best) and make the command short:

   ```powershell
   Set-Alias sones "$env:LOCALAPPDATA\Programs\Sones\sones-cli.exe"
   sones --version
   sones eval splits
   ```

2. **Encrypted folder.** Turn on BitLocker for the drive that will hold
   `%USERPROFILE%\sones-eval\` (or use another BitLocker volume and pass it
   with `--out D:\sones-eval`). Do not put it in OneDrive, Google Drive,
   Dropbox or any synced folder.
3. **Plan speakers.** At least 8 speakers (≥ 3 physicians or residents,
   ≥ 3 nurses; mixed sexes and ages). Assign codes **in pairs of the same
   role**: e.g. `S01`+`S02` physicians, `S03`+`S04` nurses, `S05`+`S06`
   physicians, `S07`+`S08` nurses. Because one of each pair is dev and the
   other test, both splits get both roles. Keep the code-to-name list **with
   the consent forms**, never with the audio.
4. **Microphones and rooms.** Two microphone kinds (a headset or USB
   microphone, and the laptop's built-in microphone) and two rooms (a quiet
   office and a realistic ward / nursing station). Use short labels:
   `--device headset|laptop`, `--room quiet|ward`.
5. **Consent.** Print `docs/consent-form-fa.md`, have each speaker read and
   sign it before anything is recorded. Store signed forms separately from
   the recordings (locked drawer or a separate encrypted folder).

## 4. Recording a session (per speaker, per room, per microphone)

1. Plug in the microphone, set Windows input volume so normal speech peaks
   around 50–70 %, and close noisy apps. List devices if needed:
   `sones --devices`.
2. Print or open the reading sheet for the speaker (optional but easier to
   read than the console):

   ```powershell
   sones eval sheet --speaker S03 --out "$env:USERPROFILE\sones-eval\sheet-S03.html"
   ```

3. Start the recorder:

   ```powershell
   sones eval record --speaker S03 --role nurse --device headset --room quiet
   # optional: --audio-device "Headset Microphone (USB Audio)"  --out D:\sones-eval
   ```

   Roles: `physician`, `resident`, `nurse`, `other`.
4. For every prompt: press **Enter** to start, the speaker reads the
   sentence once at a natural dictation pace (numbers read naturally, e.g.
   «صد و بیست روی هشتاد»), press **Enter** to stop. The tool prints length,
   peak and level and warns about clipping or a too-quiet take; press
   **Enter** to keep or **r** to redo. **s** skips an item, **q** quits.
   Fixed-length controls (silence, room noise, cough/keyboard) stop by
   themselves.
   - Silence: nobody speaks or moves; do not touch the microphone.
   - Room noise: record the ward as it is; the speaker stays silent.
   - Cough/keyboard: cough, clear the throat and type; no words.
   - Non-medical paragraph: read it at a normal pace.
5. A session takes ~15–20 minutes (≈100 sentences + 4 controls). It can be
   stopped with **q** and resumed with the **same command**: items already
   recorded for that speaker/room/microphone are skipped.
6. Repeat for the second room and the second microphone when possible
   (each combination is its own session with the same command and a
   different `--room` / `--device`).
7. Delete and re-record any take with off-script speech that could identify
   a person.

Files are written as `wav\<speaker>\<speaker>_<room>_<device>_<id>.wav`
(16 kHz, mono, 16-bit) and listed in `manifest.csv` with columns
`speaker, role, device, room, item_id, kind, split, file, duration_ms,
sample_rate, recorded_unix, script_version`. Paths in the manifest are
relative, so the whole folder can be moved as one unit.

## 5. Check the recordings

```powershell
sones eval check --manifest "$env:USERPROFILE\sones-eval\manifest.csv"
```

It prints recordings and speakers per split and fails on any problem: a
speaker in both splits, a sentence from the other split, an unknown id, a
missing / non-16 kHz / non-mono WAV, a duplicate, or a non-pseudonym
speaker code.

## 6. Second-person reference check

The reference of every sentence is the script text (digits written as
digits). After the first dev run, a second person listens to every sample
listed under *Samples to review by ear* in the report and confirms the
speaker read the script as written. A misread take is re-recorded (delete
its WAV and its manifest line, then run the same `record` command again) —
the reference is never edited to match the audio.

## 7. Running the evaluation

**Dev (as often as needed, the only numbers used for tuning):**

```powershell
sones eval run --manifest "$env:USERPROFILE\sones-eval\manifest.csv" --split dev
```

**Test (once per release, after the release candidate is frozen):**

```powershell
sones eval run --manifest "$env:USERPROFILE\sones-eval\manifest.csv" --split test --release 0.3.0
```

The test split refuses to run without `--release`, and refuses a second run
for the same release (logged in `test-runs.csv` next to the manifest).
`--allow-repeat` exists only to re-run the *identical* build after a crash
or power failure; never to try again after a change.

Each run loads the models once, streams every recording through the same
TinyASR session and text pipeline the app uses (taking `asr.profile`,
`processing.*` and the other settings from the normal sones config, or from
`--config FILE`), and writes `reports\eval-<split>-<unix time>.md` and
`.json` next to the manifest (`--out DIR` to change). Exit code 0 = done,
3 = a negative control hallucinated (gate failed), 1 = error.

To hear what the app wrote for one flagged sample, transcribe that file on
its own (prints to the console only, nothing is saved):

```powershell
sones --transcribe "$env:USERPROFILE\sones-eval\wav\S03\S03_quiet_headset_neg_004.wav"
```

## 8. Metrics

All metrics compare the **final text** (ASR + text pipeline, what the user
sees) with the final text the pipeline makes from the **verbatim
reference**, after orthographic normalization (NFKC, lowercase,
Arabic→Persian yeh/kaf, no ZWNJ/tatweel, ASCII digits, punctuation removed
except `.`/`/` between digits — the same rules as
`scripts/benchmark_asr.py`).

| Metric | Definition |
|---|---|
| WER / CER | word / character edit distance ÷ reference length, over all script sentences |
| Raw recognizer WER | raw ASR output vs verbatim script text (diagnostic) |
| Medical-term recall | expected style-guide terms (script `terms` column) found in the output ÷ expected; whole-word, **case-sensitive** (`Cr` ≠ `CR`) |
| Medical-term precision | expected terms found ÷ all lexicon terms the output contains |
| Term recall ceiling | the same recall for the pipeline on the perfect transcript (should be 100 %; lower = a pipeline gap, not an ASR error) |
| Numbers exact | sentences whose numbers (e.g. `120`, `80`, `0.5`) all appear, in order, with nothing extra ÷ sentences with numbers |
| Number recall | reference numbers found ÷ reference numbers |
| Doses exact | `dose` sentences with numbers exact **and** every expected drug / route / frequency term |
| Negation preservation | annotated negation cues (`ندارد`, `نشد`, `انکار`, `denies`, …) kept ÷ annotated |
| Negation insertions | negation cues in the output that the reference does not have |
| Hallucinations | words on silence / noise / cough+keyboard controls, plus medical terms on non-medical speech (controls and `general` sentences). **Must be 0** |
| Latency | end of audio → final text (engine finalization + text pipeline), p50 / p95 / max; first partial; real-time factor |

Latency is measured by replaying the recordings faster than real time, so
it is the processing cost; the live wait additionally includes the
end-of-utterance detection delay.

Every number is broken down by category, role, microphone and room. **Read
every sample listed under missed negation, inserted negation, number
mismatch, dose mismatch and hallucination individually** — those are the
clinically dangerous errors, and a good average can hide them.

## 9. Tuning rule and the `asr_corrections.toml` freeze

`data/asr_corrections.toml` was tuned on the same 60 synthetic samples it
is scored on, so it is **frozen**:

- It changes only with **dev-split** evidence: the misrecognition must be
  seen in at least two dev recordings from at least two speakers, and the
  admission rule in the file header still applies.
- Every change appends an entry to
  `data/eval/asr-corrections-changelog.md` with the new fingerprint, the
  change, the dev-set evidence and the `eval-dev-…` report it comes from.
  CI (`tests/asr_corrections_freeze.rs`) fails when the file changes without
  a matching entry, and when any entry cites an `eval-test-…` report.
- Never open test-split per-sample results while choosing a rule. Test is
  run once per release, after tuning is finished, and published as it is.

The same discipline applies to any other setting chosen from evaluation
results (profile, beam, rule tables): choose on dev, report on test once.

## 10. What to report

Commit only a results document (`docs/benchmark-real-speech.md`) with the
aggregate tables of the test report (and optionally the dev report, marked
as dev), speaker / role / microphone / room counts, the release and
fingerprints from the report header, and the limits (read speech of
invented sentences, number of speakers). No per-speaker rows, no audio, no
transcripts.

## 11. Data handling after the run

- Keep `manifest.csv`, `test-runs.csv` and `reports\` with the recordings in
  the encrypted folder; reports contain ids and scores, not text.
- Delete recordings and reports at the retention date on the consent form
  (at most 12 months after recording).
- On withdrawal, delete that speaker's folder `wav\<code>\` and their
  manifest lines immediately; re-run dev if needed. Published aggregates
  are not recomputed retroactively unless the speaker asks and it is
  feasible.

## Appendix: older synthetic-style manifests

`scripts/benchmark_asr.py` still runs TOML manifests in the synthetic format
(`benchmarks/manifest.example.toml`); it is kept for the synthetic benchmark
and for comparisons, but real-speech results come from `sones eval run`.
