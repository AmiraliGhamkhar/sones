# Medical style guide

**Status: adopted (Phase 5, 2026-12-14).** This document states how clinical terms, abbreviations, units and doses are *written* in sones output. It is enforced in three places:

- **Rule lint** (`tests/style_lint.rs`, configured by `data/style_lint.toml`, runs in CI with `cargo test`): every target in `data/corrections.toml` and `data/asr_corrections.toml` must follow §1–§5. A violation fails the build.
- **Formatter stage** (`src/processing/formatter.rs`, after terminology): fixes the written form of units and fixed symbols in the dictated text itself (§3, §6). Form only: it never changes a digit.
- **Typography** (`src/processing/cleanup.rs`, last text stage): Persian punctuation and Persian/Latin spacing.
- **Fidelity guard** (`src/processing/fidelity.rs`, after typography): digits, dose units and negations must survive every stage (§9). The rule-audit lint (`tests/rule_audit_lint.rs`) keeps the rule table free of conflicts and of short abbreviations produced from everyday words.

Sections marked *guidance* describe preferred writing that no stage rewrites automatically, because doing so would change a value or swap one unit for another.

Owner decisions already taken (2026-12-13):

- **D3**: dosing frequencies use the US convention **BID / TID / QID** (not BD / TDS).
- **D4**: output digits stay **ASCII** (`0-9`), also inside Persian sentences.

Safety comes first. Wherever a style rule and the clinical-safety invariants of the pipeline disagree, safety wins: the formatter may change letter case and the written form of a unit, but **never a digit, a decimal separator, a range, a dose value or a negation**.

## 1. Letter case

| Kind | Rule | Right | Wrong |
|---|---|---|---|
| Generic drug names (INN) | lowercase, also mid-sentence | `aspirin`, `metformin`, `diazepam` | `Aspirin`, `Metformin` |
| Brand names | Capitalized as the trademark | `Lasix`, `Plavix` | `lasix` |
| Anatomy and common clinical nouns | lowercase mid-sentence | `aorta`, `elbow`, `tumor`, `chest` | `Aorta`, `Elbow`, `Tumor` |
| Eponyms (person names) | Capitalized; no possessive `'s` | `Parkinson disease`, `Babinski sign`, `Glasgow Coma Scale` | `parkinson disease`, `Parkinson's disease` |
| Sentence start | Normal sentence case still applies to English sentences | `Aspirin 81 mg daily.` | — |

Because Persian has no letter case, a Latin term inside a Persian sentence is treated as **mid-sentence** (lowercase unless it is an eponym, a brand or an abbreviation).

**Sentence-initial capitalization (existing behavior, kept):** the pipeline never changes the case of a sentence's first word. English sentences keep the case the recognizer and the punctuation model produced (`Aspirin was stopped`). A Latin term that a rule writes for a Persian word is lowercase even at the start of a sentence (`aspirin قطع شود`), because it sits in a Persian sentence. Live delivery (`src/app/live.rs`) adds spacing and a closing full stop only; it does not capitalize. Pinned by `tests/processing_format.rs`.

**Lint:** a Title-case word in a rule target (`Aspirin`, `Elbow`) fails unless it is in `capitalized_words` (eponyms such as `Achilles`, `Foley`, `Trendelenburg`; brands such as `Betadine`, `Vicryl`; approved mixed-case abbreviations such as `Hb`, `Cr`, `Na`) or the whole target is a listed instrument name (`Morse Fall Scale`). Phase 5 lowercased 359 targets.

## 2. Standard abbreviations

Write these exactly as shown (case matters):

| Abbreviation | Meaning |
|---|---|
| `BP` | blood pressure |
| `HR` | heart rate |
| `RR` | respiratory rate |
| `T` | temperature (in vital-sign lines) |
| `SpO2` | peripheral oxygen saturation |
| `HbA1c` | glycated hemoglobin |
| `ECG` | electrocardiogram (not `EKG`) |
| `MI` | myocardial infarction |
| `ICU` | intensive care unit |
| `eGFR` | estimated glomerular filtration rate |
| `Cr` | creatinine (not `CR`, which reads as "complete response") |
| `CBC`, `CRP`, `FBS` | complete blood count, C-reactive protein, fasting blood sugar |

When the source ships two spellings of the same abbreviation (for example `CR` and `Cr`), only the form in this table is valid. **Lint:** no two applied targets may spell the same token in different case. Phase 5 spelled out the two `CR` targets (`cardiorespiratory`, `controlled respiration`) and changed `EKG` to `ECG`.

Nursing terms (Phase 5 nursing domain set): `I&O` (intake and output), `GCS`, `Braden scale`, `Morse Fall Scale`, `NANDA-I`, `nursing diagnosis`, `NPO`, `PRN`, `IV`, `IM`, `SC`, `V/S` (vital signs), `pulse oximetry`, `pressure injury`, `fall risk`.

## 3. Units (SI / UCUM)

| Write | Not |
|---|---|
| `mg` | `mgs`, `MG`, `mg.` |
| `mL` | `ml`, `cc` |
| `mcg` (in prescriptions) | `µg` (misread as `mg`) |
| `mmHg` | `mm Hg`, `mmhg` |
| `mg/dL` | `mg/dl`, `mg%` |
| `mmol/L` | `mmol/l`, `mM` |
| `bpm` | `BPM`, `b/m` |
| `°C` | `C`, `° C`, `deg C` |
| `/min` | `pm`, `per min` |
| `%` | `percent` |

Spacing: **one space between the number and the unit** (`5 mg`, `37.2 °C`, `120/80 mmHg`). The only exception is percent, which is written closed: `98%`.

**Formatter:** `5mg` → `5 mg`, `120/80mmHg` → `120/80 mmHg`, `37°C` → `37 °C`, `98 %` → `98%`, `ml` → `mL`, `mg/dl` → `mg/dL`, `mmol/l` → `mmol/L`, `meq/l` → `mEq/L`, `mmhg`/`mm Hg` → `mmHg`, `BPM` → `bpm`, `spo2`/`SPO2` → `SpO2`, `hba1c` → `HbA1c`. Simple units (`ml`, `MG`, `BPM`) are re-cased only right after a number; compound units and the fixed symbols anywhere; `Mg` (magnesium) never. If the digits of the output differ from the input in any way, the formatter returns its input unchanged.

*Guidance:* `cc` → `mL` and `µg` → `mcg` are **not** rewritten in dictated text (that would replace a unit, not re-case it); the lint keeps them out of rule targets. Persian unit words (`میلی‌گرم`, `درصد`) are left as dictated.

## 4. ISMP error-prone notation

Follows the ISMP *List of Error-Prone Abbreviations, Symbols, and Dose Designations*.

| Rule | Right | Wrong |
|---|---|---|
| Always a leading zero before a decimal point | `0.5 mg` | `.5 mg` |
| Never a trailing zero after a whole number | `5 mg` | `5.0 mg` |
| Never `U` or `IU` for units | `10 units` | `10 U`, `10 IU` |
| Never `QD` / `QOD` | `daily`, `every other day` | `QD`, `QOD` |
| Never abbreviate a drug name | `diazepam`, `morphine sulfate` | `DZP`, `MS`, `MSO4` |
| Never `µg` in prescriptions | `mcg` | `µg` |
| No `>`/`<` in orders where words are clearer | `greater than` | `>` |

A rule whose target is an ISMP-banned form is a style violation and must be either rewritten or marked `category = "unsafe"` / `dangerous = true` so it is never applied automatically.

**Lint:** `banned_tokens` in `data/style_lint.toml` (`U`, `IU`, `QD`, `QOD`, `HS`, `qhs`, `TIW`, `SSI`, `SQ`, `cc`, `µg`, `D/C`, `DC`, `BD`, `TDS`, `EKG`, and drug-name abbreviations `MS`, `MSO4`, `MgSO4`, `DZP`, `Pen`, `HCT`, `HCTZ`, `PTU`, `CPZ`, `AZT`), trailing zeros (`5.0`) and naked decimals (`.5`) fail in any applied target. Phase 5 rewrote `DZP` → `diazepam` and `Pen` → `penicillin`. The `DC` targets stay because their rules are `unsafe` and never apply.

**Owner exception:** `SC` (subcutaneous) is on the ISMP list (ISMP prefers `subcut`), but the owner listed `SC` in the nursing set, so it is kept as a deliberate, documented exception (`owner_exceptions`). Changing it is one line in `data/style_lint.toml` plus the `SC` targets.

*Guidance:* the leading-zero and trailing-zero rules are **not** applied to dictated text: adding or removing a digit is never allowed, so `.5 mg` and `5.0 mg` are typed as dictated and left for the clinician's review.

## 5. Dosing frequencies (D3)

| Write | Meaning |
|---|---|
| `BID` | twice daily |
| `TID` | three times daily |
| `QID` | four times daily |
| `q8h` (any `qNh`) | every N hours |
| `PRN` | as needed |
| `daily` | once daily (never `QD`) |
| `HS` is discouraged; write `at bedtime` | |

`BD` and `TDS` are not used. Phase 5 rewrote the `BD` target (`دو بار در روز` → `BID`) and both `TDS` targets (→ `TID`), and wrote the hourly frequencies as `q2h`, `q3h` and `q1h` (from `Q2H`, `Q3H`, `QH`).

**Owner decisions, 2026-12-21 (v0.3.1):**

| Said | Typed |
|---|---|
| «دو بار در روز», «دوبار در روز», «دو نوبت در روز» | `q12h` (was `BID`) |
| «بی آی دی», typed `BID`, `b.i.d.` | `BID` (unchanged) |
| «روزی یکبار», «روزی یک بار», `qd`, `QD`, `q.d.` | `daily` |
| «سی سی» right after a number («۵ سی سی») | `mL` (the number is never touched) |
| «سی سی» anywhere else | as dictated |
| «ناشتا», «پس از» | as dictated (Persian) |
| `PT`, `PE`, `RR`, `Ca`, `SR` | as dictated (never expanded) |

Frequencies that carry a number word are text-layer rules only (`data/corrections.toml`): they run on the committed sentence, are never streamed before the sentence ends and are never decoder-biased. «سه بار در روز» → `TID` and «چهار بار در روز» → `QID` are unchanged.

## 6. Vital-sign template

One line, comma-separated, in this order when present:

```
BP: 120/80 mmHg, HR: 88 bpm, RR: 18/min, T: 37.2 °C, SpO2: 98%
```

- Label, colon, one space, value, one space, unit (except `%`).
- Blood pressure is systolic/diastolic with no spaces around `/`.
- Digits are ASCII (D4). Values are never rounded or reformatted.

**Dictated vital signs (owner, 2026-12-22; `src/processing/context.rs`).**
After a label the terminology stage wrote, the spoken connectors take the
notation of the nursing forms; the numbers are never touched:

| Dictated | Typed |
|---|---|
| «تی ۳۶ ممیز ۷» (30–45 only) | `T 36.7` |
| «اس پی او تو ۹۷ درصد» | `SpO2 97%` |
| «پی آر ۸۸ در دقیقه», «آر آر ۲۲ بار در دقیقه» (also `HR`) | `PR 88/min`, `RR 22/min` |
| «بی پی ۱۴۰ روی ۸۵» | `BP 140/85` |
| «۸۵ میلی‌متر جیوه», «۱۴۰ روی ۹۰ میلی‌متر جیوه» (no label needed) | `85 mmHg`, `140/90 mmHg` |
| «درد قفسه سینه» | `chest pain` (bilingual: «درد قفسه سینه (chest pain)») |

Not rewritten: a bare «درجه» (an angle or a grade as well; the guard keeps
it apart from `°C` — «درجه سانتی‌گراد» is `°C` as before), «تی» before a
number outside 30–45 (e.g. «تی ۴»), number words («نود درصد»), «درصد» or
«در دقیقه» without a label, and «۲۰ گیج» (a `G` after a number would read as
grams to the guard). The fidelity guard counts «a روی b» and `a/b` as the
same value.

*Guidance:* the formatter fixes the unit spacing and case inside such a line; it does not reorder, relabel or insert labels.

## 7. What the lint checks

- Title-case words in applied targets only from the eponym/brand/abbreviation allowlist (§1).
- No ISMP-banned form, trailing zero or naked decimal in an applied target (§4, §5).
- No non-canonical unit spelling in a target (`ml`, `mg/dl`, `mmhg`, `mm Hg`, `BPM`, …) (§3).
- No duplicate source after normalization, and no case-conflicting targets (`CR`/`Cr`).
- No garbage source: a token welding Persian and Latin letters (`آنزیمهای Heartی`, `Cسی یو` — both removed in Phase 5), an empty source, or a source equal to its target.
- The lint's own test proves each check fires on a known-bad example.

## 8. Persian separators (ZWNJ) and ezafe (Step 1)

ASR writes the gap inside a Persian phrase three ways: a space (`آی سی یو`), a zero-width non-joiner U+200C (`آی‌سی‌یو`) or nothing (`آرآی`). For **matching**, the terminology stage treats them alike:

- Space and ZWNJ are always the same separator.
- "Nothing" counts as a separator only after a non-joining letter (`ا آ د ذ ر ز ژ و`), where the glued spelling looks the same. After a joining letter, the glued form is a different written word (`انتی` is not `ان تی`) and matches only if the rule table lists it.
- A ZWNJ inside a word still joins it. `میلی‌جیوه` is one word, so no rule fires on half of it.

For **output**:

- Text that no rule rewrites is left exactly as dictated, separators included.
- A Persian rule target (ASR corrections) is written with its standard ZWNJ (`دسی‌لیتر`, `می‌شود`, plural `‌ها`).

**Ezafe.** A match may carry an ezafe marker: kasra `ِ` or hamza `ٔ` after any word, `‌ی` / ` ی` after a final `ه` (`معده‌ی`), or a glued `ی` after a final `ا`/`و` (`زانوی`).

- A Latin target drops the marker, since English has no ezafe: `زانوی چپ` → `knee چپ`.
- A Persian target keeps it, written `ه‌ی` after a final `ه`.
- A `ی` on a consonant-final word (`خونی`) is not ezafe and does not match.

## 9. Fidelity guard (Step 1)

The last stage of the pipeline (`src/processing/fidelity.rs`) checks that the output still carries exactly the dictated:

- digit sequences, with their decimal and ratio separators;
- dose units after them, compared by canonical unit (`src/processing/units.rs`), so `میلی‌گرم` and `mg` are the same unit;
- digit identifiers (`SpO2`, `HbA1c`, `q8h`). A new one may appear only when a rule target writes it;
- negation cues: Persian `نه`, `نمی‌…`, `ن`-verbs such as `ندارد` / `نیست` / `نشد`, `عدم`, `منفی`, `بدون`, `فاقد`, `هیچ`, `انکار`, `رد شد`; English `no`, `not`, `denies`, `negative`, `without`, `absent`, `non-…`, `…n't`.

If any of these changed, the guard reverts the offending rule replacement or stage for that sentence. If the sentence still differs, the guard uses the normalized sentence. It logs the stage and the kind of change, never the text.

Rules are held to the same standard when they load: a rule whose target would change its own source's numbers, units, identifiers or negations is refused. `D5W` counts as "5 %", so `دکستروز 5 درصد در آب` → `D5W` passes.

## 10. Medical lexicon (v0.3.0, v0.3.1)

`data/medical_lexicon.toml`, generated by `scripts/build_medical_lexicon.py` from the owner's dictionary and nursing templates, adds rules under the same standard as `data/corrections.toml`: outputs follow §1–§5, nothing with a digit, number word or negation cue is rewritten, ISMP forms are never an output, and existing rules keep their decisions. Three consequences for written output:

- A spoken letter spelling is typed as the term alone: «سی بی سی» → `CBC`, «اس پی او تو» → `SpO2`, «آی وی لاین» → `IV-Line` (no `source (target)` gloss, both halves say the same thing).
- Unambiguous ISMP frequency inputs are normalized to the safe form: `qd` → `daily`, `qod` → `every other day`, `SQ` → `SC` (§4, §5). Ambiguous ones (`OD`, `U`, `IU`, `cc`, `µg`, `ss`, `gr`, `HS`, `D/C`) stay as dictated.
- Persian terms that the owner's templates write in Persian (diet names, departments, «مددجو», «فلبیت», «دیورز», «جوراب واریس») stay Persian; the decoder is only biased toward spelling them correctly.

v0.3.1 (2026-12-21):

- «پی او تو» is PO2 (a blood-gas value), not pulse oximetry: it is typed as dictated, never `SpO2` (and never split into «PO تو»). «اس پی او تو» → `SpO2` is unchanged.
- Route `SC` from a bare «زیر پوستی» / «زیرجلدی» / «زیر جلدی» only next to a drug, a dose or an injection (a number + dose unit, «تزریق», «آمپول», «دوز», «انسولین», «هپارین» … within three words in the same clause; `src/processing/context.rs`). A finding stays Persian: «آمفیزم زیر پوستی», «خونریزی زیر پوستی ندارد». «تزریق زیرجلدی» → `SC` as before.
- **Placement** (`data/lexicon/placement.csv`, owner-approved): the decoder is biased only toward rare or loanword clinical terms placed «دیکودر». Frequencies with numbers and unit/dose-form words are text-layer only (after the sentence ends); common words and negations are never biased. Unit words (`میلی اکی والان`, `میلی گرم`, `واحد`, `سی سی` …) can never be bias phrases (`Lexicon::validate`).
- The decoder guard also compares spoken units with the number said before each («بیست میلی گرم» can never become «بیست میلی اکی والان»), and a biased word must be a near-spelling of what was heard (at most 40 % of its letters changed), so a well-recognized ordinary word («فلویید») is never swapped for a lexicon term («فلبیت»).

Every decision and exclusion: `docs/medical-dictionary-review.md`.

## Sources

- WHO International Nonproprietary Names (INN) programme.
- ISMP List of Error-Prone Abbreviations, Symbols, and Dose Designations.
- UCUM (Unified Code for Units of Measure) and the SI Brochure, BIPM.
- AMA Manual of Style, chapters on eponyms and units of measure.
