# Medical dictionary review (v0.3.0 2026-12-20, updated v0.3.1 2026-12-21)

This is the review of the owner's medical dictionary and nursing templates
that became `data/medical_lexicon.toml`. Every decision below is encoded in
`scripts/build_medical_lexicon.py` (decision tables `dec(...)`,
`TEMPLATE_TERMS`, `BIAS_EXTRA`, `EXTRA_SPELLED`, `SPELL_BLOCK`); the TOML is
generated from it and must not be edited by hand
(`python3 scripts/build_medical_lexicon.py --check` fails when it is stale;
`--exclusions` prints the exclusion table of the appendix).

## Inputs

| Input | Content |
|---|---|
| `data/lexicon/persian_english_medical_dictionary.csv` | **Owner dictionary, 2026-12-21** (UTF-8): 575 rows, 280 English concepts (`شماره, فارسی, English, دسته, نوع, اختصارها و معادل‌های دیگر`). The build reads the concept list and each concept's preferred Persian term («اصلی») from it, normalizes Arabic ي / ى / ك to Persian and drops exact duplicates (17; 558 rows kept). It fails unless every row names a known concept and every concept appears: both dictionaries describe the same concepts. |
| `data/lexicon/placement.csv` | Owner-approved placement of every dictionary row (v0.3.1): decoder bias candidate / text layer (number or frequency, after the sentence ends) / text layer with a number only (unit; never biased) / none (common word) / none (negation; never biased) / kept (two meanings). **Only «دیکودر» rows may be biased.** |
| `data/lexicon/medical_dictionary.csv` | Owner dictionary, 2026-12-20: 282 concepts, 1,557 rows (`id, category, preferred_en, preferred_fa, variant, notes`): stable concept ids and the written variants. |
| `data/lexicon/nursing_templates_fa.txt` | Owner nursing-report templates (sanitized, no patient data). |
| `data/corrections.toml`, `data/asr_corrections.toml` | Existing reviewed rules. **Their decisions win**: a spoken form they already map is never re-mapped by the lexicon. |

The owner also supplied the dictionary as a PDF. The PDF has a typo in the
q12h row («هر ۲۱ ساعت» instead of «هر ۱۲ ساعت»), so the CSV is the source of
truth; the PDF is not used.

## Result

- **313 entries** (278 dictionary concepts after 4 merges, 35 template terms), 313 spoken forms.
- **218 spoken forms rewritten** by the text layer, **49 written variants**
  normalized (`b.i.d.` → `BID`, `qd` → `daily`, `EKG` → `ECG` …), **305 bias
  forms** for the decoder (302 distinct phrases).
- **243 dictionary variants excluded**, each with its reason (appendix).
- Nothing that carries a digit, a number word or a negation cue is rewritten or biased.

## Safety rules applied to every entry

1. Outputs follow the style guide: English clinical terms (owner decision
   2026-12-12), **BID/TID/QID** (D3), ASCII digits (D4).
2. Nothing with a digit, a number word or a negation cue is rewritten or biased
   (dose/frequency/negation safety); the fidelity guard checks it again at run time.
3. ISMP error-prone forms are **never an output**. As *inputs*, only the
   unambiguous ones are normalized to the safe form (`qd` → `daily`,
   `qod` → `every other day`, `SQ`/`subq` → `SC`); ambiguous ones (`OD`, `U`,
   `IU`, `cc`, `µg`, `ss`, `gr`, `HS`, `D/C`) are left exactly as dictated.
4. Everyday Persian words are never rewritten and never biased.
5. A Persian phrase that the owner's templates write in Persian stays Persian
   (diet names, departments, «مددجو», «فلبیت», «دیورز» …): these are biased
   only, so the recognizer spells them right, but they are typed as dictated.
6. Deterministic rules only; no LLM, no network.

## Problems found and decisions

### Variants that map to two concepts (23)

A variant listed under two concepts cannot be rewritten safely: whichever
target wins is wrong half the time. Decision: **never rewritten**; the more
specific concept keeps it only where it is unambiguous.

| Variant | Concepts | Decision |
|---|---|---|
| `qd`, «روزی یکبار», "once daily" | time_frequency_0001 / 0002 (both "daily") | Concepts merged; `qd`/`QD`/`q.d.` (ISMP) normalized to `daily` as input only. |
| `OD` | once daily vs right eye | ISMP; never rewritten. |
| `PT` | physical therapy (department_0137) vs prothrombin time (lab_0209) | `PT` = prothrombin time only (template «CBC لخته BG PT PTT»); not a department synonym. |
| `PE` | pulmonary embolism vs physical examination | Excluded from both; the full terms are rewritten. |
| `RR` | respiratory rate vs recovery room | `RR` = respiratory rate (vital-sign template); not a recovery-room synonym. |
| `SR` | sedimentation rate vs review of systems | Excluded from both. |
| `Ca`, `CA`, `Ca.` | calcium vs cancer | `Ca` = calcium (existing opt-in rule); not a cancer synonym. |
| `GU` | genitourinary department vs system | department_0132 merged into anatomy_0276. |
| `CXR` | vital_signs_0078 vs radiology_0247 | Merged into radiology_0247. |
| «سی سی» / `cc` | units_0039 (mL) vs units_0041 (cc) | Merged (cc = mL); `cc` is ISMP-banned and a unit is never swapped, so «سی سی»/`cc` stay as dictated. |
| «پس از» | after (misc_0097) vs status post (misc_0113) | Everyday words; never rewritten. |
| «صبح», «عصر», «شب», AM, PM | morning/evening vs every morning/evening | Everyday or ambiguous; never rewritten. |
| `Neuro`, `Psych` | departments vs systems | Excluded from the departments. |
| `PR` | rectal route vs pulse rate | See below. |

### Wrong or unsafe synonyms

| Problem | Decision |
|---|---|
| «دو بار در روز» listed under **q12h** | v0.3.0: conflicted with BID (D3). **v0.3.1 owner decision (2026-12-21): «دو بار در روز», «دوبار در روز», «دو نوبت در روز» → `q12h`**, as a text-layer rule (`data/corrections.toml`; it carries a number word, so the lexicon never rewrites or biases it). Typed or spelled BID stays `BID`. |
| «پی او تو» listed as a spoken form of **SpO2** | v0.3.1: wrong concept. «پی او تو» is PO2, a blood-gas partial pressure («گازهای خون شریانی پی او تو ۶۰» was typed «ABG SpO2 60»). Removed; a keep rule types it as dictated. «اس پی او تو» → `SpO2` stays. |
| «زیر پوستی» → `SC` everywhere | v0.3.1: «آمفیزم زیر پوستی» (subcutaneous emphysema) and «خونریزی زیر پوستی» are findings, not routes. A bare route word is typed `SC` only next to a drug, dose or injection (`src/processing/context.rs`); the bare «زیرجلدی» / «زیر جلدی» → `SC` rules of `data/corrections.toml` were removed for the same reason. «تزریق زیرجلدی» → `SC` stays. |
| «ناشتا» listed under **before meals** | Wrong concept: «ناشتا» means fasting / NPO, not before meals. Removed. The existing «ناشتا» → NPO rule is in the `unsafe` category and can never be enabled; NPO is not rewritten from «ناشتا». |
| `SaO2` listed as **SpO2** | Arterial saturation from a blood gas is not pulse oximetry. Excluded. |
| `STEMI`/`NSTEMI` under MI, `DM1`/`DM2`/`T1DM`/`T2DM` under diabetes mellitus, `FT4`/`FT3` under T4/T3, `TTE` under echo, Crohn / ulcerative colitis under IBD, `GFR` under eGFR, `cTnI`/`cTnT` under troponin, `NT-proBNP` under BNP | **Subtypes or different measurements are not synonyms.** Excluded (kept as dictated). |
| `PR` listed under **rectal** | The owner's templates use `PR` for **pulse rate** («PR: ___»). `PR` is never a rectal synonym; «پی آر» is typed `PR` (template term `tpl_pr`). |
| «فشار خون بالا» → HTN, «چربی خون بالا» → hyperlipidemia | A finding is not a diagnosis; never infer a diagnosis from a measurement. Excluded. |
| `HCT` under Hct | ISMP: HCT = hydrochlorothiazide. Excluded. |
| `gtt` under GTT | Case conflict with gtt (drops). Excluded. |
| q12h row in the PDF reads «هر ۲۱ ساعت» | PDF typo; the CSV («هر ۱۲ ساعت») is used. |

### ISMP error-prone abbreviations

`qd`, `qod`, `OD`, `U`/`u`, `IU`, `cc`, `µg`/`ug`, `ss`, `gr`, `HS`/`hs`/`h.s.`,
`D/C`/`DC`/`D.C.` are never an output. Only `qd` (→ `daily`) and `qod`
(→ `every other day`) are normalized as inputs, because they have a single
meaning in a frequency position; all others are ambiguous or would swap a
unit and are left exactly as dictated.

### Duplicate concepts merged (4)

time_frequency_0002 → 0001 (daily), units_0041 → units_0039 (mL),
vital_signs_0078 → radiology_0247 (CXR), department_0132 → anatomy_0276
(genitourinary).

### Letter-name spellings

Acronym outputs get their letter-name spelling as a spoken form («سی بی سی» →
`CBC`, «اس پی او تو» → `SpO2`, «آی وی لاین» → `IV-Line`). Spellings that
collide with words or each other are blocked (`SPELL_BLOCK`: «ای اف», «سی وی دی»).
A spelling is typed as the term **alone** (`CBC`), not bilingually
(«سی بی سی (CBC)»), because both halves say the same thing.

## Vocabulary added in v0.3.5 (2026-12-29)

Owner request: a larger vocabulary with the pronunciations and spellings
nurses use. 43 common ward drugs (`VOCAB_TERMS` in
`scripts/build_medical_lexicon.py`, source `vocab_0.3.5`), e.g. مورفین,
انوکساپارین, فوروزماید, ونکومایسین, سفتریاکسون, پنتوپرازول, دگزامتازون,
نوراپی نفرین.

- The owner's reports write drug names in Persian («داروی مورفین 4
  میلی‌گرم», «انوکساپارین 40 میلی‌گرم SC daily»), so each entry's output is
  the usual Persian spelling, not the INN (the INN is in the note).
- The decoder is biased toward the usual spelling only; the other spellings
  (23 forms: «مرفین», «فورزماید», «فوروسماید», «وانکومایسین»,
  «پانتوپرازول», «دکسامتازون», «سفتریاکسن», «انوکسپارین» …) are rewritten to
  it, in both term styles.
- Not included: brands («لازیکس», «پلاویکس»), classes, and spellings that
  are everyday words («معرفین» for مورفین). The filters for numbers,
  negations, units and everyday words apply as to every entry.
- Not measured on real speech; synthetic and template checks only
  (`tests/medical_lexicon.rs`, `v035_ward_drugs_and_their_spellings`).

### Clinical, medical and nursing terms (v0.3.5)

`VOCAB_CLINICAL` in the same script: about 90 signs, symptoms, procedures,
devices and nursing-care terms (تاکی کاردی, دیس پنه, هیپوکسی, هماتوری,
الیگوری, هیپوتانسیون, اینتوباسیون, ونتیلاتور, تراکئوستومی, کلستومی,
ترانسفوزیون, چست تیوب, شالدون, هموواک, ساکشن, نبولایزر …).

- The first form is the usual spelling. When an existing default rule
  already writes it («سوند» → catheter, «آسیت» → ascites, «بخیه» →
  suturing), that target is the entry's output; otherwise the usual Persian
  spelling is.
- The decoder is biased toward the usual spelling only; other spellings and
  pronunciations are rewritten to the output («دیسپنی», «هایپوکسی»,
  «هماچوری», «اولیگوری», «هایپوتنشن», «ونتیلاتر», «انتوباسیون»,
  «تراکیاستومی», «کولوستومی», «ترانسفیوژن», «چست تیوپ», «ویزنگ», «کرکل» …).
- Left out on purpose: lay synonyms («قانقاریا»), verbs («نبولایز شد»),
  words with another everyday meaning («سنترال», «انما», «ادم»/«آدم»), and
  forms the negation guard reads as a cue («انفیوژن»). A form another entry
  or rule already maps elsewhere is dropped at build time.

## Behaviour changes in v0.3.1 (2026-12-21)

Verification fixes:

1. «پی او تو» is no longer typed `SpO2` (see above).
2. Unit and dose-form words are never bias phrases: «میلی اکی والان», «سوسپانسیون»,
   «شیاف», «ویال» were removed from `BIAS_EXTRA`, the build drops any bias form that
   contains a unit word, and `Lexicon::validate` refuses one. The decoder guard
   (`protected_signature`) now also compares each spoken unit with the number said
   before it, so «بیست میلی گرم» can never become «بیست میلی اکی والان».
3. Lowercase `qd` is normalized to `daily` like `QD` (the v0.3.0 exclusion removed it).
4. «زیر پوستی» → `SC` only next to a drug, dose or injection.
5. Biasing never replaces a well-recognized ordinary word: a biased change must be a
   near-spelling of what the plain search heard (≤ 40 % of the letters), so
   «فلویید ندارد» is never turned into «فلبیت ندارد».

Owner decisions (2026-12-21): «ناشتا» stays Persian; «دو بار در روز» / «دوبار در روز» /
«دو نوبت در روز» → `q12h` (typed/spoken BID stays BID); «روزی یکبار» / «روزی یک بار» →
`daily`; «سی سی» → `mL` only as a unit right after a number (the number untouched);
«پس از» stays Persian; `PT`, `PE`, `RR`, `Ca`, `SR` are left as dictated.

Placement policy: the decoder is biased only toward rare or loanword clinical terms
(placement «دیکودر»); frequencies with numbers and units are text-layer only (the
committed sentence); common words and negations are never biased. Bias forms removed by
the placement table: «در مواقع لزوم», «به هنگام نیاز» (text layer), «آنمی», «سدیم»,
«سوفل» (common words).

## Behaviour changes in v0.3.0

- Spoken letter spellings type the term alone: «سی بی سی» → `CBC` (no bilingual gloss).
- Rule loader relaxed in one case: a **reviewed** rule may rewrite a protected
  frequency code when neither side has a digit (`qd` → `daily`, `qod` → `every
  other day`, `SQ` → `SC`). Anything that carries digits must keep them exactly.
- Persian clinical terms the dictionary maps to an English output are now
  written in English, e.g. «انسولین» → `insulin`, «پنومونی» → `pneumonia`.
  The style regression corpus pins for these two changed, and one
  `tests/processing_cleanup.rs` assertion (the restored «پنومونی» / «سی تی اسکن»
  are now `pneumonia` / `CT scan`).
- `data/style_lint.toml` and `data/rule_audit_lint.toml` allowlists extended
  for the lexicon's reviewed outputs.

## Known limitations

- «سی بی سی» is sometimes recognized as «۳۰ بی ۳۰» (number words). The
  decoder guard refuses any biased result that changes numbers, so this
  miss is not corrected: correctness of numbers comes first.
- Measured on synthetic TTS voices only (`docs/benchmark-v0.3.0-lexicon-biasing.md`).
  Real clinician speech is not yet measured.

## Appendix: every excluded variant (243)

Reason counts: ambiguous abbreviation 47, different clinical concept, not a synonym 44, everyday word: rewriting it would change ordinary Persian text 40, ISMP error-prone abbreviation 18, lay or broader term, not equivalent 17, single letter / symbol 12, carries a negation cue: never rewritten 11, single letter 6, mixed-script variant 6, existing opt-in rule 6, kept as dictated 5, carries a number: never rewritten 3, synonym kept as dictated 3, see units_0039 2, carries a number: the text layer writes q12h 1, English word «bid» 1, wrong concept: fasting 1, trailing period 1, symbol, digit-like 1, conflicts with units_0041 1, English «I'm» typed without apostrophe 1, digit variant 1, existing dangerous rule 1, conflicts with misc_0097 1, conflicts with anatomy_0278 1, conflicts with anatomy_0282 1, kept: existing opt-in rule «نارسایی قلبی» → HF 1, obsolete synonym 1, existing rule 1, a finding, not a diagnosis: never infer a diagnosis from a measurement 1, a finding, not a diagnosis 1, obsolete Latin 1, case conflict with gtt 1, kept 1, conflicts with diagnosis_0151 in the dictionary 1, never re-cased to mg 1, short word, kept as dictated 1.

| Concept | Variant | Reason |
|---|---|---|
| time_frequency_0002 | od | ISMP error-prone abbreviation (OD = right eye) |
| time_frequency_0002 | OD | ISMP error-prone abbreviation (OD = right eye) |
| time_frequency_0002 | o.d. | ISMP error-prone abbreviation (OD = right eye) |
| time_frequency_0010 | دو بار در روز | carries a number: the text layer writes q12h (data/corrections.toml, owner decision 2026-12-21); typed/spoken BID stays BID |
| time_frequency_0011 | صبح و شب | lay or broader term, not equivalent |
| time_frequency_0011 | bid | English word «bid» |
| time_frequency_0014 | HS | ISMP error-prone abbreviation (half-strength vs bedtime) |
| time_frequency_0014 | hs | ISMP error-prone abbreviation |
| time_frequency_0014 | h.s. | ISMP error-prone abbreviation |
| time_frequency_0015 | ناشتا | wrong concept: fasting (NPO), not before meals; «ناشتا» → NPO is a dangerous rule already |
| time_frequency_0018 | آزاد | everyday word: rewriting it would change ordinary Persian text |
| time_frequency_0018 | freely | lay or broader term, not equivalent |
| time_frequency_0019 | now | different clinical concept, not a synonym |
| time_frequency_0019 | urgent | different clinical concept, not a synonym (urgent ≠ STAT) |
| time_frequency_0020 | morning | different clinical concept, not a synonym (morning ≠ every morning) |
| time_frequency_0021 | evening | different clinical concept, not a synonym |
| time_frequency_0021 | هر شب | different clinical concept, not a synonym (every night ≠ every evening) |
| units_0028 | کرم | everyday word: rewriting it would change ordinary Persian text (cream / worm) |
| units_0034 | mg. | trailing period (style guide §3) |
| units_0035 | µg | ISMP error-prone abbreviation (µg misread as mg) |
| units_0035 | ug | ISMP error-prone abbreviation |
| units_0036 | گرم | everyday word: rewriting it would change ordinary Persian text (gram / warm) |
| units_0036 | g | single letter |
| units_0040 | L | single letter |
| units_0040 | l | single letter |
| units_0044 | ۵ میلی‌لیتر | carries a number: never rewritten (dose/frequency safety); a volume, not a synonym |
| units_0045 | ۱۵ میلی‌لیتر | carries a number: never rewritten (dose/frequency safety); a volume, not a synonym |
| units_0033 | ss | ISMP error-prone abbreviation (ss misread as 55) |
| units_0033 | ½ | symbol, digit-like |
| units_0038 | gr | ISMP error-prone abbreviation (gr confused with gram) |
| units_0038 | دانه | everyday word: rewriting it would change ordinary Persian text |
| units_0039 | سی سی | conflicts with units_0041 (cc); cc is ISMP-banned, a unit is never swapped (style guide §3) |
| units_0041 | cc | ISMP error-prone abbreviation (input left as dictated: a unit is never rewritten) |
| units_0041 | سی سی | see units_0039 |
| units_0041 | سی‌سی | see units_0039 |
| units_0043 | U | ISMP error-prone abbreviation (U misread as 0/4) |
| units_0043 | u | ISMP error-prone abbreviation |
| units_0043 | IU | ISMP error-prone abbreviation (IU misread as IV/10) |
| route_0049 | خوراکی | everyday word: rewriting it would change ordinary Persian text (also «snack») |
| route_0049 | دهانی | everyday word: rewriting it would change ordinary Persian text |
| route_0050 | وریدی | everyday word: rewriting it would change ordinary Persian text (rule-audit common word) |
| route_0051 | عضلانی | everyday word: rewriting it would change ordinary Persian text |
| route_0051 | im | English «I'm» typed without apostrophe |
| route_0053 | ID | ambiguous abbreviation (several meanings in clinical text) |
| route_0054 | زیر زبان | everyday word: rewriting it would change ordinary Persian text |
| route_0055 | PR | ambiguous abbreviation (several meanings in clinical text) (PR = pulse rate in the owner's templates) |
| route_0055 | شیاف مقعدی | different clinical concept, not a synonym (a dose form) |
| route_0056 | PV | ambiguous abbreviation (several meanings in clinical text) |
| route_0057 | اسپری | everyday word: rewriting it would change ordinary Persian text |
| route_0057 | نبولایزر | different clinical concept, not a synonym (a device) |
| route_0057 | INH | ambiguous abbreviation (several meanings in clinical text) (isoniazid) |
| route_0058 | موضعی | everyday word: rewriting it would change ordinary Persian text (also «local», e.g. local anesthesia) |
| route_0058 | TOP | everyday word: rewriting it would change ordinary Persian text |
| route_0058 | top | everyday word: rewriting it would change ordinary Persian text |
| route_0059 | TD | ambiguous abbreviation (several meanings in clinical text) |
| route_0060 | IT | ambiguous abbreviation (several meanings in clinical text) |
| route_0061 | IA | ambiguous abbreviation (several meanings in clinical text) |
| route_0064 | اینتوبه | different clinical concept, not a synonym (a procedure/state) |
| route_0064 | ET | ambiguous abbreviation (several meanings in clinical text) |
| route_0068 | بینی | everyday word: rewriting it would change ordinary Persian text |
| vital_signs_0069 | VS | ambiguous abbreviation (several meanings in clinical text) (versus) |
| vital_signs_0074 | SaO2 | different clinical concept, not a synonym (arterial saturation, from a blood gas, is not pulse oximetry) |
| vital_signs_0074 | O2 sat | digit variant; left as dictated |
| vital_signs_0074 | پی او تو | different clinical concept, not a synonym (PO2 = partial pressure of oxygen, a blood-gas value; kept as dictated, v0.3.1) |
| vital_signs_0081 | US | ambiguous abbreviation (several meanings in clinical text) (also the word «us») |
| vital_signs_0081 | U/S | ambiguous abbreviation (several meanings in clinical text) |
| diet_0083 | ناشتا | existing dangerous rule (never applied): fasting ≠ nothing by mouth in every context |
| diet_0083 | هیچ چیز از دهان | carries a negation cue: never rewritten |
| diet_0083 | ناشتا / هیچ چیز از راه دهان | carries a negation cue: never rewritten |
| diet_0084 | ورودی و خروجی | everyday word: rewriting it would change ordinary Persian text |
| diet_0093 | تغذیه از راه NG | mixed-script variant |
| misc_0094 | c | single letter / symbol |
| misc_0094 | c̄ | single letter / symbol |
| misc_0095 | s | single letter / symbol |
| misc_0095 | s̄ | single letter / symbol |
| misc_0095 | بدون | carries a negation cue: never rewritten |
| misc_0095 | فاقد | carries a negation cue: never rewritten |
| misc_0096 | a | single letter / symbol |
| misc_0096 | ā | single letter / symbol |
| misc_0097 | p | single letter / symbol |
| misc_0097 | p̄ | single letter / symbol |
| misc_0102 | F | single letter / symbol |
| misc_0102 | ♀ | single letter / symbol |
| misc_0103 | M | single letter / symbol |
| misc_0103 | ♂ | single letter / symbol |
| misc_0110 | AM | ambiguous abbreviation (several meanings in clinical text) |
| misc_0110 | صبح | everyday word: rewriting it would change ordinary Persian text; conflicts with time_frequency_0020 |
| misc_0111 | PM | ambiguous abbreviation (several meanings in clinical text) |
| misc_0111 | شب | everyday word: rewriting it would change ordinary Persian text |
| misc_0111 | عصر | everyday word: rewriting it would change ordinary Persian text; conflicts with time_frequency_0021 |
| misc_0113 | پس از | conflicts with misc_0097 (after); everyday |
| misc_0113 | بعد از عمل | different clinical concept, not a synonym |
| misc_0114 | رد تشخیص | carries a negation cue: never rewritten («رد») |
| misc_0114 | رد کردن | carries a negation cue: never rewritten |
| misc_0098 | DC | ISMP error-prone abbreviation (discontinue vs discharge) |
| misc_0098 | D/C | ISMP error-prone abbreviation |
| misc_0098 | D.C. | ISMP error-prone abbreviation |
| misc_0098 | قطع | everyday word: rewriting it would change ordinary Persian text |
| misc_0098 | ترخیص | everyday word: rewriting it would change ordinary Persian text |
| misc_0106 | نرمال | everyday word: rewriting it would change ordinary Persian text (normal ≠ within normal limits) |
| misc_0107 | بدون دیسترس | carries a negation cue: never rewritten |
| misc_0107 | بدون دیسترس حاد | carries a negation cue: never rewritten |
| misc_0108 | SOB | ambiguous abbreviation (several meanings in clinical text) (also an insult) |
| misc_0109 | بدون آلرژی | carries a negation cue: never rewritten |
| misc_0109 | بدون حساسیت دارویی | carries a negation cue: never rewritten |
| misc_0109 | بدون آلرژی شناخته‌شده | carries a negation cue: never rewritten |
| misc_0109 | NKA | kept as dictated |
| department_0118 | theatre | everyday word: rewriting it would change ordinary Persian text |
| department_0119 | RR | ambiguous abbreviation (several meanings in clinical text) (RR = respiratory rate) |
| department_0120 | مراقبت ویژه | lay or broader term, not equivalent (intensive care in general) |
| department_0121 | مراقبت قلبی | lay or broader term, not equivalent |
| department_0124 | ER | ambiguous abbreviation (several meanings in clinical text) |
| department_0124 | ED | ambiguous abbreviation (several meanings in clinical text) (erectile dysfunction) |
| department_0124 | اورژانس | everyday word: rewriting it would change ordinary Persian text |
| department_0125 | درمانگاه | everyday word: rewriting it would change ordinary Persian text |
| department_0128 | MR | ambiguous abbreviation (several meanings in clinical text) (mitral regurgitation) |
| department_0130 | زنان | everyday word: rewriting it would change ordinary Persian text |
| department_0130 | زایمان | everyday word: rewriting it would change ordinary Persian text |
| department_0134 | Neuro | conflicts with anatomy_0278 |
| department_0134 | اعصاب | everyday word: rewriting it would change ordinary Persian text |
| department_0135 | Psych | conflicts with anatomy_0282 |
| department_0135 | NP | ambiguous abbreviation (several meanings in clinical text) |
| department_0136 | SS | ambiguous abbreviation (several meanings in clinical text) |
| department_0136 | SW | ambiguous abbreviation (several meanings in clinical text) |
| department_0137 | PT | ambiguous abbreviation (several meanings in clinical text) (PT = prothrombin time, lab_0209) |
| diagnosis_0143 | HF | kept: existing opt-in rule «نارسایی قلبی» → HF |
| diagnosis_0143 | نارسایی قلبی | existing opt-in rule (→ HF) |
| diagnosis_0144 | CHD | synonym kept as dictated |
| diagnosis_0145 | STEMI | different clinical concept, not a synonym (a subtype) |
| diagnosis_0145 | NSTEMI | different clinical concept, not a synonym (a subtype) |
| diagnosis_0145 | AMI | kept as dictated |
| diagnosis_0148 | COLD | obsolete synonym |
| diagnosis_0149 | سرماخوردگی | lay or broader term, not equivalent (common cold) |
| diagnosis_0151 | Ca | ambiguous abbreviation (several meanings in clinical text) (Ca = calcium) |
| diagnosis_0151 | CA | ambiguous abbreviation (several meanings in clinical text) |
| diagnosis_0151 | Ca. | ambiguous abbreviation (several meanings in clinical text) |
| diagnosis_0151 | کارسینوم | different clinical concept, not a synonym (carcinoma is a subtype) |
| diagnosis_0151 | بدخیمی | lay or broader term, not equivalent |
| diagnosis_0152 | OA | ambiguous abbreviation (several meanings in clinical text) |
| diagnosis_0153 | RA | ambiguous abbreviation (several meanings in clinical text) (right atrium) |
| diagnosis_0153 | روماتیسم مفصلی | lay or broader term, not equivalent |
| diagnosis_0154 | DM1 | different clinical concept, not a synonym (type 1) |
| diagnosis_0154 | DM2 | different clinical concept, not a synonym (type 2) |
| diagnosis_0154 | T1DM | different clinical concept, not a synonym |
| diagnosis_0154 | T2DM | different clinical concept, not a synonym |
| diagnosis_0154 | دیابت | existing rule (→ diabetes) |
| diagnosis_0155 | فشار خون بالا | a finding, not a diagnosis: never infer a diagnosis from a measurement |
| diagnosis_0155 | HT | ambiguous abbreviation (several meanings in clinical text) |
| diagnosis_0156 | چربی خون بالا | a finding, not a diagnosis |
| diagnosis_0156 | دیس‌لیپیدمی | different clinical concept, not a synonym |
| diagnosis_0157 | CRF | ambiguous abbreviation (several meanings in clinical text) |
| diagnosis_0158 | دیالیزی | lay or broader term, not equivalent |
| diagnosis_0159 | رفلاکس | lay or broader term, not equivalent |
| diagnosis_0159 | سوزش سر دل | lay or broader term, not equivalent (heartburn) |
| diagnosis_0159 | رفلاکس معده | lay or broader term, not equivalent |
| diagnosis_0161 | Crohn | different clinical concept, not a synonym (a subtype) |
| diagnosis_0161 | ulcerative colitis | different clinical concept, not a synonym |
| diagnosis_0161 | کرون | different clinical concept, not a synonym |
| diagnosis_0161 | کولیت اولسراتیو | different clinical concept, not a synonym |
| diagnosis_0162 | PE | ambiguous abbreviation (several meanings in clinical text) (PE = physical examination, history_0197) |
| diagnosis_0165 | ASHD | kept as dictated |
| diagnosis_0167 | SIRS | different clinical concept, not a synonym |
| diagnosis_0167 | عفونت خون | lay or broader term, not equivalent |
| diagnosis_0168 | عفونت ریه | lay or broader term, not equivalent |
| diagnosis_0169 | RAD | ambiguous abbreviation (several meanings in clinical text) |
| diagnosis_0169 | بیماری راه‌های هوایی | lay or broader term, not equivalent |
| diagnosis_0173 | MDD | different clinical concept, not a synonym |
| diagnosis_0173 | افسردگی | everyday word: rewriting it would change ordinary Persian text |
| diagnosis_0174 | GAD | different clinical concept, not a synonym |
| diagnosis_0174 | اضطراب | everyday word: rewriting it would change ordinary Persian text |
| diagnosis_0175 | شکستگی | existing opt-in rule (→ Fx) |
| diagnosis_0175 | شکسته | everyday word: rewriting it would change ordinary Persian text |
| diagnosis_0176 | کبودی | everyday word: rewriting it would change ordinary Persian text |
| diagnosis_0177 | پارگی | everyday word: rewriting it would change ordinary Persian text |
| diagnosis_0177 | بریدگی | everyday word: rewriting it would change ordinary Persian text |
| diagnosis_0179 | CP | ambiguous abbreviation (several meanings in clinical text) (cerebral palsy) |
| diagnosis_0180 | HA | ambiguous abbreviation (several meanings in clinical text) |
| history_0185 | CC | ambiguous abbreviation (several meanings in clinical text) (cc = cubic centimeter) |
| history_0185 | c/c | ambiguous abbreviation (several meanings in clinical text) |
| history_0186 | PI | ambiguous abbreviation (several meanings in clinical text) |
| history_0187 | PH | ambiguous abbreviation (several meanings in clinical text) (pH) |
| history_0187 | سابقه بیماری | everyday word: rewriting it would change ordinary Persian text |
| history_0189 | FH | ambiguous abbreviation (several meanings in clinical text) |
| history_0190 | SH | ambiguous abbreviation (several meanings in clinical text) |
| history_0191 | SR | ambiguous abbreviation (several meanings in clinical text) (SR = sedimentation rate, lab_0208) |
| history_0192 | recipe | obsolete Latin; English word |
| history_0192 | نسخه | everyday word: rewriting it would change ordinary Persian text |
| history_0193 | تشخیص | everyday word: rewriting it would change ordinary Persian text (templates: «تشخیص پرستاری») |
| history_0197 | PE | ambiguous abbreviation (several meanings in clinical text) (PE = pulmonary embolism) |
| history_0199 | A&P | ambiguous abbreviation (several meanings in clinical text) (assessment and plan) |
| history_0200 | m | single letter |
| history_0201 | AAOx3 | carries a number: never rewritten (dose/frequency safety) |
| lab_0205 | هموگلوبین | existing opt-in rule (→ Hb) |
| lab_0206 | HCT | ISMP error-prone abbreviation (HCT = hydrochlorothiazide) |
| lab_0206 | هماتوکریت | existing opt-in rule (→ Hct) |
| lab_0207 | پلاکت | existing opt-in rule (→ PLT) |
| lab_0208 | SR | ambiguous abbreviation (several meanings in clinical text) |
| lab_0210 | زمان PTT | mixed-script variant |
| lab_0212 | FBG | synonym kept as dictated |
| lab_0212 | FPG | synonym kept as dictated |
| lab_0214 | A1C | kept as dictated |
| lab_0214 | A1c | kept as dictated |
| lab_0215 | gtt | case conflict with gtt (drops) |
| lab_0216 | اوره | different clinical concept, not a synonym (urea ≠ BUN) |
| lab_0216 | urea | different clinical concept, not a synonym |
| lab_0217 | کراتینین | existing opt-in rule (→ Cr) |
| lab_0217 | Creat | kept |
| lab_0218 | GFR | different clinical concept, not a synonym (measured, not estimated) |
| lab_0220 | K | single letter |
| lab_0222 | Ca | conflicts with diagnosis_0151 in the dictionary; Ca = calcium only |
| lab_0223 | Mg | never re-cased to mg (style guide §3) |
| lab_0221 | کلر | everyday word: rewriting it would change ordinary Persian text (chlorine) |
| lab_0224 | P | single letter |
| lab_0224 | فسفر | everyday word: rewriting it would change ordinary Persian text |
| lab_0228 | TBil | different clinical concept, not a synonym |
| lab_0228 | DBil | different clinical concept, not a synonym |
| lab_0228 | total bilirubin | different clinical concept, not a synonym |
| lab_0228 | direct bilirubin | different clinical concept, not a synonym |
| lab_0232 | کلسترول بد | lay or broader term, not equivalent |
| lab_0233 | کلسترول خوب | lay or broader term, not equivalent |
| lab_0236 | FT4 | different clinical concept, not a synonym (free T4) |
| lab_0236 | free T4 | different clinical concept, not a synonym |
| lab_0237 | FT3 | different clinical concept, not a synonym (free T3) |
| lab_0237 | free T3 | different clinical concept, not a synonym |
| lab_0238 | NT-proBNP | different clinical concept, not a synonym |
| lab_0238 | پپتید ناتریورتیک نوع B | mixed-script variant |
| lab_0239 | cTnI | different clinical concept, not a synonym |
| lab_0239 | cTnT | different clinical concept, not a synonym |
| lab_0242 | اسمیر سل | different clinical concept, not a synonym (a smear test) |
| lab_0242 | tuberculosis smear | different clinical concept, not a synonym |
| lab_0245 | آنتی‌ژن سطحی هپاتیت B | mixed-script variant |
| lab_0246 | آنتی HCV | mixed-script variant |
| lab_0246 | آنتی‌بادی هپاتیت C | mixed-script variant |
| radiology_0250 | BE | ambiguous abbreviation (several meanings in clinical text) |
| radiology_0250 | B.E. | ambiguous abbreviation (several meanings in clinical text) |
| radiology_0251 | GIS | ambiguous abbreviation (several meanings in clinical text) |
| radiology_0252 | GBS | ambiguous abbreviation (several meanings in clinical text) (Guillain-Barré syndrome, group B strep) |
| radiology_0255 | TTE | different clinical concept, not a synonym (a specific approach) |
| drug_class_0263 | مسکن | everyday word: rewriting it would change ordinary Persian text (also «housing») |
| drug_class_0268 | مدر | short word, kept as dictated |
| drug_class_0269 | اسپری تنفسی | lay or broader term, not equivalent |
| anatomy_0278 | CNS | different clinical concept, not a synonym (central nervous system only) |
| anatomy_0280 | خون | everyday word: rewriting it would change ordinary Persian text |
