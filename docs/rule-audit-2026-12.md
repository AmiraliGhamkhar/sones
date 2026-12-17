# Rule audit, December 2026 (Step 1)

Scope: `data/corrections.toml` (854 rules before, **841 after**) and `data/asr_corrections.toml` (13 rules, unchanged). Every change below is pinned by a test: `tests/rule_audit_lint.rs` (lint, runs in CI), `tests/processing_separators.rs` and the `s1_*` cases in `tests/data/medical_regression_corpus.toml`.

Principles applied (owner decisions and the style guide): clinical safety first, so a rule never changes a digit, dose, unit or negation; Persian clinical words become English terms; a two-letter abbreviation is only written when it is unambiguous and was not produced from an everyday word.

## Removed (14)

| Source | Old target | Why |
|---|---|---|
| `Joint حیف` | hip | Garbage source: «حیف» means "pity" (an ASR mishearing of «هیپ»). `مفصل هیپ` / `مفصل ران` → hip already exist. |
| `تعویض کامل Joint حیف` | THA | Same garbage «حیف». `تعویض کامل مفصل هیپ` → THA exists. |
| `مفصل حیف` | hip | «حیف» is not a clinical word. |
| `V/S فوتیدار` | V/S stable | «فوتیدار» is not a Persian word. `V/S پایدار` → V/S stable exists. |
| `نرمال‌سالین` (ZWNJ) | NS | Same source as `نرمال سالین` once ZWNJ ≡ space, with a conflicting target. Owner decision: spoken «نرمال سالین» → `normal saline`; `NS` only from the spoken letters «ان اس» (added below). |
| `عدم پیگیری` (opt-in) | DS | DS is not "lost to follow-up" and reads as "double strength". The source carries the negation «عدم», which the target dropped. |
| `قطع پیگیری` (opt-in) | DS | Same wrong target. |
| `میانه روز` | MD | MD reads as "doctor of medicine"; an everyday phrase (noon). |
| `میانه شب` | MN | Not a standard abbreviation; an everyday phrase (midnight). |
| `نبض` (opt-in) | HR | Pulse is not heart rate: «نبض رادیال» became "HR رادیال". |
| `وریدی` (opt-in) | IV | «وریدی» means venous: «خون وریدی» became "IV خون". |
| `امی` (opt-in) | MI | Not a clinical word (a name / "illiterate"); MI was a guess. |
| `تنفس` (opt-in) | RR | Breathing is not respiratory rate: «دستگاه تنفس» became "دستگاه RR". `تعداد تنفس` → RR exists. |
| `از راه دهان چیزی نخورد` | NPO | The source's negation «نخورد» disappeared (the fidelity check refuses any rule that drops a negation). The spoken letters «ان پی او» still give `NPO`. |

## Targets changed (10)

| Source | Old → new | Why |
|---|---|---|
| `کراتین` (opt-in) | Cr → `creatine` | Creatine is not creatinine. `کراتینین` → Cr (opt-in) is unchanged. |
| `دکستروز سالین` | DS → `dextrose saline` | DS reads as "double strength". |
| `دور سر` | HC → `head circumference` | «دور سر» is also "around the head"; HC is ambiguous. |
| `دور شکم` | AC → `abdominal circumference` | AC also means "before meals" (ante cibum). |
| `زیر بغل` | Ax → `axilla` | Everyday word for armpit; Ax is not standard. |
| `آنتی بادی`, `آنتی‌بادی` | Ab → `antibody` | Ab is ambiguous (also abortion). |
| `آب مقطر` | DW → `distilled water` | DW is confusable with D5W (dextrose in water). |
| `هپارین لاک` | HL → `heparin lock` | HL is not a standard abbreviation. |
| `داخل جلدی` | ID → `intradermal` | ID is ambiguous (identification, infectious disease). |

## Made opt-in (2)

`بعد از ظهر` → PM and `قبل از ظهر` → AM are everyday phrases («بعد از ظهر امروز» became "PM امروز"). They are now `context_dependent` (disabled by default).

## Added (1)

`ان اس` → `NS` (owner decision above).

## Two-letter targets reviewed and kept

Every rule whose target is one or two characters was checked for collisions with common Persian words.

- **Spelled letter names** (`آی وی` → IV, `ام آی` → MI, `بی پی` → BP, `اس سی` → SC, `پی تی` → PT, …): kept. The speaker spelled the letters. A glued spelling is matched only after a non-joining letter (`آرآی` = `آر‌آی`), never across a joining one (`انتی` is not `ان تی` → NT).
- **Multi-word clinical phrases** (`ضربان قلب` → HR, `تعداد تنفس` → RR, `سکته قلبی` → MI, `نارسایی قلبی` → HF, `کسر جهشی` → EF, `زمان پروترومبین` → PT, `شاخص مقاومت` → RI, `ضخامت پشت گردنی` → NT, `اتاق عمل` → OR, …): kept. These are unambiguous phrases, not everyday words.
- **SC**: kept, as the documented owner exception (`docs/medical-style-guide.md` §4).
- **Opt-in single words** (`سدیم` → Na, `پتاسیم` → K, `کلسیم` → Ca, `منیزیم` → Mg, `هموگلوبین` → Hb, `کراتینین` → Cr, `دما` → T, `شکستگی` → Fx, …): kept as opt-in. Each one is listed with its reason in `data/rule_audit_lint.toml` (`reviewed_short_targets`).

## Lint (CI)

`tests/rule_audit_lint.rs`, configured by `data/rule_audit_lint.toml`, fails the build when:

- two sources are the same after normalization and ZWNJ ≡ space but have different targets (new same-target duplicates are capped at today's 96 redundant ZWNJ/space copies, which the matcher dedupes);
- the engine reports a conflict or refuses a rule on fidelity grounds (with and without opt-in rules);
- a one- or two-character target is reached from a single word that is not on the reviewed list, or a default-applied one from an everyday word in `common_words` (directly or through a generated glued spelling);
- an applied rule changes the numbers, units, digit identifiers or negation cues of its own source;
- a removed rule comes back, NS gets another source, or creatine maps to creatinine.

The lint's last test proves that each check fires on a known-bad example.

## Changed test expectations

- `tests/processing_fst.rs::persian_zwnj_variants` pinned "a ZWNJ rule must not match the space spelling". Step 1 reverses this on purpose: separator canonicalization exists so that rules match however ASR wrote the separator.
- `tests/processing_adversarial.rs` (`دمای`): «دمای» is the ezafe form of «دما» and now matches it. The longer word «دمایی» still does not.
- `tests/processing_terminology.rs` (`D5.0W`): the fidelity check refuses a target that implies "5.0 %" when the source never said "percent". The unit-free `D5.0` still applies.
- Rule counts 854 → 841 in `tests/processing_terminology.rs` and `tests/processing_adversarial.rs`.
