# Real-speech evaluation protocol

**Status: Phase 6 (2026-12-14). Not yet run.** Every accuracy number published
for sones so far comes from synthetic TTS speech
(`docs/benchmark-fa-medical-synthetic.md`, `docs/benchmark-term-format.md`).
This protocol describes how to measure the app on **real clinician and nurse
voices** without ever handling patient data. Until it has been run and
reported, sones must be described as *not clinically validated*.

## 1. Principles

1. **No patient data, ever.** Speakers read *invented* sentences from the
   script in §4. No real names, dates of birth, file numbers, addresses,
   phone numbers or free dictation about real patients. A recording that
   contains anything off-script that could identify a person is deleted,
   not edited.
2. **Informed, written consent** from every speaker before recording (§2).
3. **Recordings stay out of Git** and off shared drives. The repository only
   ever holds the scripts, the manifest *template* and aggregate results.
4. **Verbatim references are checked by a second person** and are never
   "corrected" to match what the app produced.
5. **Report the limits** with the numbers: speaker count, devices, rooms,
   and that the sentences were read, not spontaneous.

## 2. Consent

Use a one-page form in Persian (and English if the speaker prefers) that
states, at minimum:

- the purpose: testing an offline dictation app; the voice is used only to
  measure recognition accuracy;
- what is recorded: the speaker reading the provided invented sentences,
  nothing else; no patient information;
- where it is kept: on one encrypted device owned by the study lead, never
  uploaded to cloud services, never committed to a code repository;
- who can listen: the study lead and the reference checker only;
- retention: deleted at the end of the evaluation, or at most 12 months
  after recording, whichever comes first;
- the right to withdraw at any time without giving a reason, and that
  withdrawal deletes the speaker's recordings and their rows in any
  non-aggregated report;
- that published results are aggregate only, with no names, voices or
  transcripts of individual speakers;
- the speaker's role (physician / resident / nurse / other), recorded only
  as a category; date; signature.

Store the signed forms separately from the recordings. Assign each speaker
a code (`S01`, `S02`, …); the code-to-name list is kept with the consent
forms, not with the audio.

## 3. Speakers, devices and conditions

Aim for at least:

| Dimension | Minimum |
|---|---|
| Speakers | 8 (≥ 3 physicians, ≥ 3 nurses; mixed sexes and ages) |
| Microphones | 2 kinds: a headset/USB microphone and a laptop built-in microphone |
| Rooms | quiet office **and** a realistic ward/station with background noise |
| Speaking rate | natural rate; one pass of §4.4 deliberately fast |

Record each speaker's metadata as categories only: role, sex, age band
(e.g. 30–39), first language, microphone kind, room kind. Nothing else.

## 4. Script

Every sentence below is invented. Speakers read each one once, with a short
pause between sentences, as they would dictate into a chart. Numbers are
read naturally (e.g. «صد و بیست روی هشتاد»); the reference is written with
digits and the exact English terms the style guide requires.

The full machine-readable script with annotations is the synthetic set,
`benchmarks/fa_medical_synthetic/sentences.toml` (30 sentences): reading
the same sentences makes real and synthetic results directly comparable.
Add the blocks below on top of it.

### 4.1 Vital signs and nursing (from the synthetic set, plus)

- فشار خون بیمار ۱۴۰ روی ۹۰ میلی‌متر جیوه است
- درجه حرارت ۳۸ و نیم درجه سانتی‌گراد
- مقیاس کمای گلاسکو ۱۵ از ۱۵ است
- مقیاس برادن ۱۴ است و خطر سقوط بالا است
- جذب و دفع مایعات ۱۲۰۰ به ۸۰۰ میلی‌لیتر
- بیمار از نیمه شب ان پی او است

### 4.2 Medication orders

- سفازولین یک گرم داخل وریدی هر هشت ساعت
- متفورمین پانصد میلی‌گرم دو بار در روز
- هپارین پنج هزار واحد زیر جلدی هر دوازده ساعت
- دوز صفر و پنج دهم میلی‌گرم به جای پنج میلی‌گرم داده نشود
- وارفارین قطع شود و آی ان آر فردا چک شود

### 4.3 Cardiology, endocrine, respiratory, mixed

- در نوار قلب تغییرات ایسکمیک دیده نشد
- بیمار در سی سی یو بستری شد
- هموگلوبین ای وان سی هفت و دو دهم درصد است
- اشباع اکسیژن نود و چهار درصد در هوای اتاق است
- بیماری مزمن انسدادی ریوی دارد و سیگار نمی‌کشد
- CBC و CRP درخواست شد
- metformin 500 mg دو بار در روز
- Patient denies chest pain, heart rate 72.

### 4.4 Disfluency block (fillers and repeats)

Read these *with* the marked hesitations; they measure the cleanup stage.
The reference is the clean sentence (without the marked parts), and
`spoken_disfluencies` is the number of marked items.

| Read aloud (marked part in brackets) | Reference | spoken_disfluencies |
|---|---|---|
| [اِ] بیمار [بیمار] تب ندارد | بیمار تب ندارد | 2 |
| فشار [فشار] خون ۱۲۰ روی ۸۰ است | فشار خون 120 روی 80 است | 1 |
| [اوم] آسپرین ۸۰ میلی‌گرم روزانه | aspirin 80 میلی‌گرم روزانه | 1 |
| [خب] سابقه حساسیت دارویی ندارد | سابقه حساسیت دارویی ندارد | 1 |
| [um] the patient is [is] stable | the patient is stable | 2 |
| نه [نه]، درد قفسه سینه ندارد | نه نه، درد chest ندارد | 0 (a repeated negation is kept on purpose) |

The last row checks the safety rule: a repeated negation must survive.

Read §4.4 once at a natural rate and once deliberately fast.

## 5. Recording and files

1. Record mono WAV, 16-bit, at 16 kHz or higher, one file per sentence (or
   one file per block, split afterwards). Convert to 16 kHz mono if needed:

   ```sh
   ffmpeg -i input.wav -ac 1 -ar 16000 -sample_fmt s16 S01_q_bp_01.wav
   ```

2. Name files `<speaker>_<room>_<sentence-id>.wav`, e.g. `S03_ward_bp_01.wav`
   (`q` = quiet office, `ward` = noisy ward).
3. Listen to every file once. Delete and re-record any file with off-script
   speech that could identify a person.
4. Keep the files in an encrypted folder outside the repository (BitLocker
   volume or an encrypted archive), e.g. `D:\sones-eval\wav\`.

## 6. Manifest

Write a local manifest next to the recordings (never commit it if it holds
real paths or speaker codes you consider sensitive). Same format as
`benchmarks/manifest.example.toml` and the synthetic manifest:

```toml
description = "Real clinician speech, read invented sentences, 8 speakers (2026-xx)."

[[sample]]
id = "S03_ward_bp_01"
wav = "D:/sones-eval/wav/S03_ward_bp_01.wav"   # absolute, outside the repo
language = "fa"
reference = "فشار خون بیمار 120 روی 80 میلی‌متر جیوه است"
provenance = "Consented read speech, speaker S03 (nurse), ward room, headset mic."
authorization = "Written consent form S03, 2026-xx-xx; invented sentence, no patient data."
categories = ["real", "nurse", "ward", "headset"]
numbers_units = ["120", "80"]

[[sample]]
id = "S03_ward_dis_01"
wav = "D:/sones-eval/wav/S03_ward_dis_01.wav"
language = "fa"
reference = "بیمار تب ندارد"
provenance = "Consented read speech, speaker S03 (nurse), ward room, headset mic."
authorization = "Written consent form S03, 2026-xx-xx; invented sentence, no patient data."
categories = ["real", "nurse", "ward", "headset", "disfluency"]
negations = ["ندارد"]
spoken_disfluencies = 2
```

Copy the annotation arrays (`numbers_units`, `negations`,
`medication_dosages`, `medical_terms`, `code_switch_terms`, `term_format`)
for each sentence from `benchmarks/fa_medical_synthetic/sentences.toml`;
for the extra sentences in §4, annotate every number, negation, drug + dose
and English term the same way. Have a second person check every
`reference` against the audio before scoring.

## 7. Running the benchmark

On the Windows PC (or any machine with the release build and models):

```powershell
cargo build --release
# 1) Final text, as the user sees it (pipeline on)
python scripts\benchmark_asr.py D:\sones-eval\manifest.toml `
  --binary target\release\sones.exe --out D:\sones-eval\report-final.json
# 2) Raw recognizer output (pipeline off), for the cleanup comparison
python scripts\benchmark_asr.py D:\sones-eval\manifest.toml `
  --binary target\release\sones.exe --no-processing --out D:\sones-eval\report-raw.json
```

Optionally repeat with `--beam 8 --threads 4` (≈ `profile = "quality"`) and
`--beam 2 --threads 1 --low-cpu` (≈ `"low_end"`) to see the profile
trade-off. Never pass `--include-text` for real speech: the reports then
contain only scores, no transcript text.

## 8. What to report

From `aggregate` in each report:

| Metric | Field |
|---|---|
| WER / CER (orthography-normalized) | `wer_normalized`, `cer_normalized` |
| Numbers / units kept | `annotation_counts.numbers_units` |
| Negations kept | `annotation_counts.negations` |
| Drug names + doses kept | `annotation_counts.medication_dosages` |
| Term format accuracy / recall | `term_format_accuracy`, `term_format_recall` |
| Style violations | `style_violations` |
| Speed | `mean_rtf`, `mean_first_partial_ms`, `mean_finalization_ms` |

Break the numbers down by `categories` (role, room, microphone) from the
per-sample rows. **Read every sample with a missed negation, number or dose
individually** — those are the clinically dangerous errors, and a good
average can hide them.

### Fillers and repeats

Each sample row has `fillers_left` and `repeats_left` (standalone fillers
and adjacent exact word repeats remaining in the output, counted the way
the cleanup stage defines them; numbers, negations, grammatical
reduplication and spelled-out letter names are not counted) and
`spoken_disfluencies` (from the manifest). The aggregate sums all three.

For the disfluency block (`categories` contains `disfluency`):

- recognizer-level disfluencies = `fillers_left + repeats_left` in
  `report-raw.json` (how many the recognizer actually transcribed — it may
  already drop some);
- removed by cleanup = raw count − final count;
- **residual rate** = final (`fillers_left + repeats_left`) ÷
  `spoken_disfluencies`;
- check that the repeated-negation row still contains «نه نه» in the
  final text (inspect that one sample by hand).

## 9. Data handling after the run

- Commit only a results document (`docs/benchmark-real-speech.md`) with
  aggregate numbers, speaker/device counts and the limits.
- Keep `report-*.json` with the recordings; they contain sample ids and
  scores, not text.
- Delete recordings and reports at the retention date in the consent form;
  delete one speaker's material immediately on withdrawal.
