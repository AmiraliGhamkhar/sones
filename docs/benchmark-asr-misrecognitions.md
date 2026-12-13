# Stable ASR misrecognitions and the Phase 4 cleanup stage (2026-12-14)

Phase 4 adds a deterministic cleanliness stage to the text pipeline
(`src/processing/cleanup.rs`, `data/asr_corrections.toml`). This page records
which misrecognitions were turned into correction rules, which were rejected
and why, and the benchmark numbers before and after.

## Pipeline order

`normalize → disfluencies (processing.remove_fillers) → ASR corrections →
terminology → typography → bidi`

* **Disfluencies** (default on): standalone fillers «اِم», «اوم», «ممم», «اه»,
  utterance-initial «خب»; "um", "uh", "hmm", lowercase "er" ("ER" is kept);
  adjacent exact word repeats. Never in or next to a numeric/dose/unit/negation
  span, never a token with a digit, never «نه نه»/"no no", never grammatical
  reduplication («کم کم», «قطره قطره»).
* **ASR corrections**: restore the Persian spelling of a stable misrecognition,
  so the terminology rules then see the right word. Same guards as terminology.
* **Typography** (always on): `,` `;` `?` after Persian letters become
  `،` `؛` `؟`; touching Persian/Latin letters are separated (ZWNJ before a
  Persian suffix on a Latin word, `CT‌ها`; a space otherwise); no space
  before closing punctuation, one space after separating punctuation. Never
  inside a numeric span, never next to a digit.

## Evidence (synthetic set, beam 4, recognizer output)

| Recognized | Intended | Samples | Rule |
|---|---|---|---|
| همو گلوبین | هموگلوبین | lab_hb_16_f, hba1c_19_f, hba1c_19_m | added |
| همو گلوبین ایوانسی | هموگلوبین ای وان سی | hba1c_19_f | added (then → HbA1c) |
| دستیلی‌تر / دسیلی‌تر | دسی‌لیتر | lab_hb_16_f, lab_cr_17_f, lab_cr_17_m | added |
| اشبای اکسیژن | اشباع اکسیژن | spo2_04_f | added (then → SpO2) |
| متفرمین | متفورمین | drug_metformin_08_m | added |
| پنامونی / پنمونی | پنومونی | dx_23_f, dx_23_m | added |
| تهتانی | تحتانی | neg_edema_29_f, neg_edema_29_m | added |
| سیتی اسکن | سی تی اسکن | ct_15_f, ct_15_m | added |
| پنیسیلین | پنی‌سیلین | allergy_21_f, allergy_21_m | added |
| ولیدی | وریدی | plan_24_f, plan_24_m | **rejected**: a route word; never guessed |
| عدم / آدم اندام | ادم اندام | neg_edema_29_f, neg_edema_29_m | **rejected**: «عدم» is a negation word, «آدم» a common word |
| میلیتر | میلی‌متر | bp_01_f | **rejected**: a unit that could be mm or mL |
| یه / یک | ICU | icu_12_f, icu_12_m | **rejected**: common words |
| دسیری‌تر | دسی‌لیتر | lab_hb_16_m | **rejected**: one sample, not clearly one word |
| ۱۰ و گشت / تبک و کاپ | CBC و CRP | codeswitch_30_* | **rejected**: unrecoverable; dictation guidance needed |

## Results

Same 60 synthetic samples, same binary build settings (Linux aarch64, 2 vCPU,
beam 4, threads 2, models at the tinyasr pin). Recognizer-only numbers do not
change (20.6 % normalized WER); only the final text does.

| Metric (final text, pipeline on) | Before (main @ 2fd689f) | After Phase 4 |
|---|---|---|
| WER, normalized | 24.5 % | **22.2 %** |
| WER, raw | 38.9 % | **35.8 %** |
| CER, normalized | 15.1 % | 17.2 % |
| Sentences with zero normalized errors | 17 / 60 | **23 / 60** |
| Numbers / units kept | 20 / 22 | 20 / 22 |
| Negations kept | 14 / 14 | 14 / 14 |
| Medication names + doses kept | 13 / 16 | **14 / 16** |
| Medical terms kept (as written in Persian) | 20 / 38 | **23 / 38** |

The normalized CER rise is entirely by design: three corrected samples now
reach the owner-approved English rewrite (`اشباع اکسیژن` → `SpO2`,
`هموگلوبین ای وان سی` → `HbA1c`, `اندام تحتانی` → `Lower limb`), which the
Persian reference scores as character errors. Every other changed sample got
strictly better (ct_15 ×2, lab_hb_16_f, lab_cr_17_f, dx_23 ×2,
drug_metformin_08_m, hba1c_19_m: 0 errors or fewer). No digit, dose or
negation changed in any sample.

Known recognizer error left as is: in hba1c_19_m «ایوان ۳۷ ممیز دو دهم»
(intended «ای وان سی ۷ ممیز دو دهم») becomes `37.2`. The decimal joiner is
correct for what was recognized; the value is wrong because the recognizer
heard «سی ۷» as ۳۷. This is why final text must always be reviewed.

The synthetic set contains no fillers or repeats, so the disfluency rules are
covered by tests (`tests/processing_cleanup.rs`) rather than by this
benchmark. Real-speech measurement is Phase 6.
