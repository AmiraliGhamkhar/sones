# Medical style guide (DRAFT, for owner review)

**Status: draft, Phase 0.** This document states how clinical terms, abbreviations, units and doses should be *written* in sones output. It changes no rule yet: `data/corrections.toml` and the processing pipeline are untouched. Phase 5 adds a formatter stage and a CI lint that enforce it, and fixes the rules that violate it.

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
| Sentence start | Normal sentence case still applies | `Aspirin 81 mg daily.` | — |

Because Persian has no letter case, a Latin term inside a Persian sentence is treated as **mid-sentence** (lowercase unless it is an eponym, a brand or an abbreviation).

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

When the source ships two spellings of the same abbreviation (for example `CR` and `Cr`), only the form in this table is valid.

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

A rule whose target is an ISMP-banned form is a style violation and must be either rewritten or marked `category = "unsafe"` / `dangerous = true` so it is never applied automatically (Phase 5: `diazepam → DZP`).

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

`BD` and `TDS` are not used. Where `corrections.toml` maps the same source to both `BD` and `BID`, `BID` is the valid target.

## 6. Vital-sign template

One line, comma-separated, in this order when present:

```
BP: 120/80 mmHg, HR: 88 bpm, RR: 18/min, T: 37.2 °C, SpO2: 98%
```

- Label, colon, one space, value, one space, unit (except `%`).
- Blood pressure is systolic/diastolic with no spaces around `/`.
- Digits are ASCII (D4). Values are never rounded or reformatted beyond the leading/trailing-zero rules above.

## 7. What the Phase 5 lint will check (preview)

- Every `to` target in `data/corrections.toml` that is a generic drug or anatomy term is lowercase; every eponym is capitalized.
- No target is an ISMP-banned form unless the rule is `unsafe`/`dangerous`.
- No contradictory duplicates (`CR`/`Cr`, `BD`/`BID`).
- Units in targets match section 3.
- No target contains broken mixed-script text (for example `آنزیمهای Heartی`).

## Sources

- WHO International Nonproprietary Names (INN) programme.
- ISMP List of Error-Prone Abbreviations, Symbols, and Dose Designations.
- UCUM (Unified Code for Units of Measure) and the SI Brochure, BIPM.
- AMA Manual of Style, chapters on eponyms and units of measure.
