//! Final fidelity guard (Step 1): digits, dose units, digit identifiers and
//! negations never change between the normalized input and the output.
//!
//! Includes a deterministic property test (seeded generator, no external
//! crate): thousands of adversarial sentences built from numbers, units,
//! negations, rule sources and separator variants; the pipeline output must
//! always carry the same fidelity signature as its normalized input.

use std::collections::BTreeSet;

use sones::processing::fidelity::{self, Violation, check_texts, signature};
use sones::processing::negation::count_negation_cues;
use sones::processing::normalize::normalize;
use sones::processing::terminology::{TerminologyEngine, builtin_rule_tables};
use sones::processing::{NormalizeOptions, Pipeline, TermStyle};

fn rule(from: &str, to: &str) -> toml::Table {
    let mut t = toml::Table::new();
    t.insert("from".into(), toml::Value::String(from.into()));
    t.insert("to".into(), toml::Value::String(to.into()));
    t.insert(
        "category".into(),
        toml::Value::String("specialty_terminology".into()),
    );
    t
}

fn pipeline() -> Pipeline {
    Pipeline::new(NormalizeOptions::default(), false).unwrap()
}

fn none() -> BTreeSet<String> {
    BTreeSet::new()
}

// -- rule-level refusal -----------------------------------------------------

#[test]
fn rules_that_change_digits_units_or_negations_are_refused_at_load() {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), false);
    let loaded = engine
        .load(&[
            rule("بیمار", "no patient"),     // adds a negation
            rule("مثبت", "negative"),        // flips polarity
            rule("عدم تحمل", "intolerance"), // drops «عدم»
            rule("سکته قلبی", "MI"),         // fine
        ])
        .unwrap_or_else(|e| panic!("{e}"));
    let refused: Vec<&str> = loaded
        .fidelity_rejected
        .iter()
        .map(|(s, _)| s.as_str())
        .collect();
    assert!(refused.contains(&"بیمار"), "{refused:?}");
    assert!(refused.contains(&"مثبت"), "{refused:?}");
    assert!(refused.contains(&"عدم تحمل"), "{refused:?}");
    assert_eq!(engine.apply("بیمار مثبت است", &[]), "بیمار مثبت است");
    assert_eq!(engine.apply("سابقه سکته قلبی", &[]), "سابقه MI");
}

#[test]
fn numeric_rule_with_a_different_digit_is_refused() {
    let mut raw = rule("دکستروز 5", "D50");
    raw.insert("numeric_in_source".into(), toml::Value::Boolean(true));
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), false);
    // The loader already rejects mismatched digit runs.
    assert!(engine.load(&[raw]).is_err());
}

// -- pipeline guard -----------------------------------------------------------

#[test]
fn guard_reverts_only_the_offending_replacement() {
    // «2 سی سی» is "2 cc" (a dose unit); «سی سی یو» -> CCU would eat the
    // unit. The guard reverts that one replacement and keeps the others.
    let outcome =
        pipeline().process("بیمار 2 سی سی یو و سابقه سکته قلبی دارد. بیمار در سی سی یو بستری است");
    assert_eq!(
        outcome.text,
        "بیمار 2 سی سی یو و سابقه MI دارد. بیمار در CCU بستری است"
    );
    assert_eq!(outcome.guard_events.len(), 1);
    assert_eq!(outcome.guard_events[0].sentence, 0);
    assert_eq!(outcome.guard_events[0].stage, "terminology");
    assert_eq!(outcome.guard_events[0].violation, Violation::Numbers);
}

#[test]
fn guard_events_are_empty_on_ordinary_dictation() {
    let p = pipeline();
    for text in [
        "فشار خون بیمار 120 روی 80 میلی‌متر جیوه است",
        "متفورمین 500 میلی‌گرم دو بار در روز تجویز شد",
        "بیمار تب ندارد و درد قفسه سینه را انکار می‌کند",
        "تزریق دکستروز 5 درصد در آب 500 ml",
        "اشباع اکسیژن 94 درصد در هوای اتاق است",
        "no chest pain, denies dyspnea, SpO2 98 %",
    ] {
        let outcome = p.process(text);
        assert!(
            outcome.guard_events.is_empty(),
            "{text:?}: {:?}",
            outcome.guard_events
        );
        assert!(
            check_texts(&outcome.normalized, &outcome.text, p.allowed_identifiers()).is_ok(),
            "{text:?} -> {:?}",
            outcome.text
        );
    }
}

#[test]
fn rule_targets_define_the_allowed_new_identifiers() {
    let p = pipeline();
    let allowed = p.allowed_identifiers();
    for id in ["spo2", "hba1c", "q2h", "t4"] {
        assert!(allowed.contains(id), "{id} missing from {allowed:?}");
    }
    let out = p
        .process("اشباع اکسیژن 94 درصد و هموگلوبین ای وان سی 7.2 درصد")
        .text;
    assert!(out.contains("SpO2") && out.contains("HbA1c"), "{out:?}");
}

#[test]
fn negation_next_to_a_correction_survives() {
    let p = pipeline();
    for (input, kept) in [
        ("سکته قلبی ندارد", "ندارد"),
        ("نارسایی قلبی نیست", "نیست"),
        ("بدون آی سی یو", "بدون"),
        ("عدم پاسخ به درمان", "عدم"),
        ("ضربان قلب نامنظم نمی‌شود", "نمی\u{200c}شود"),
        ("no سکته قلبی", "no"),
    ] {
        let out = p.process(input).text;
        assert!(out.contains(kept), "{input:?} -> {out:?}");
        assert_eq!(
            count_negation_cues(&out),
            count_negation_cues(&normalize(input)),
            "{input:?} -> {out:?}"
        );
    }
}

#[test]
fn digits_adjacent_to_terms_are_untouched() {
    let p = pipeline();
    for (input, kept) in [
        ("قند خون120 بود", "قند خون120"),
        ("FBS120 mg/dl", "FBS120"),
        ("آی سی یو2 پر است", "آی سی یو2"),
        ("دکستروز5 درصد", "دکستروز5"),
    ] {
        let out = p.process(input).text;
        assert!(out.contains(kept), "{input:?} -> {out:?}");
    }
}

#[test]
fn signature_ignores_written_form_but_not_value() {
    assert!(check_texts("5 میلی گرم", "5 mg", &none()).is_ok());
    assert!(check_texts("5 میلیگرم", "5 mg", &none()).is_ok());
    assert!(check_texts("120 روی 80 میلی‌متر جیوه", "120 روی 80 mmHg", &none()).is_ok());
    assert!(check_texts("۵۰۰ ml", "500 mL", &none()).is_ok());
    assert_eq!(
        check_texts("0.5 mg", "5 mg", &none()),
        Err(Violation::Numbers)
    );
    assert_eq!(check_texts("5 mg", "5 g", &none()), Err(Violation::Numbers));
    assert_eq!(
        check_texts("تب ندارد", "تب دارد", &none()),
        Err(Violation::Negations)
    );
    assert_eq!(
        check_texts("non-tender", "tender", &none()),
        Err(Violation::Negations)
    );
}

// -- property test --------------------------------------------------------------

/// xorshift64*: tiny deterministic generator (no external crate).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn pick<'a>(&mut self, items: &'a [String]) -> &'a str {
        &items[(self.next() % items.len() as u64) as usize]
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

fn vocabulary() -> Vec<String> {
    let mut v: Vec<String> = [
        // numbers, doses, ratios
        "5",
        "38.5",
        "120/80",
        "0.5",
        "۱۲",
        "۹۸",
        "500",
        "2",
        "10:00",
        "7.2",
        // units, with separator variants
        "mg",
        "mcg",
        "ml",
        "cc",
        "mmHg",
        "%",
        "IU",
        "units",
        "میلی گرم",
        "میلی\u{200c}گرم",
        "میلیگرم",
        "سی سی",
        "درصد",
        "درجه",
        "ساعت",
        "میلی متر جیوه",
        // negations
        "ندارد",
        "نیست",
        "نشد",
        "نمی\u{200c}شود",
        "نمی شود",
        "نه",
        "عدم",
        "بدون",
        "منفی",
        "فاقد",
        "no",
        "not",
        "denies",
        "negative",
        "without",
        "absent",
        "non-tender",
        // fillers / glue / punctuation
        "بیمار",
        "و",
        "در",
        "است",
        "دارد",
        "اِم",
        "خب",
        "که",
        ".",
        "،",
        "؟",
        // letter names and ezafe material
        "ای",
        "اف",
        "بی",
        "اس",
        "سی",
        "یو",
        "آی",
        "ان",
        "ِ",
        "ی",
        // digit identifiers
        "q8h",
        "SpO2",
        "HbA1c",
        "D5W",
        "T4",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    // Real rule sources (every 7th applied one), with ZWNJ/space swapped.
    let tables = builtin_rule_tables().unwrap();
    for (i, t) in tables.iter().enumerate() {
        if i % 7 != 0 {
            continue;
        }
        if let Some(src) = t.get("from").and_then(|v| v.as_str()) {
            v.push(src.to_string());
            v.push(src.replace(' ', "\u{200c}"));
            v.push(src.replace('\u{200c}', " "));
        }
    }
    v
}

fn random_sentence(rng: &mut Rng, vocab: &[String]) -> String {
    let len = 2 + (rng.next() % 11) as usize;
    let mut s = String::new();
    for k in 0..len {
        if k > 0 {
            match rng.next() % 10 {
                0 => s.push('\u{200c}'),
                1 => {}
                _ => s.push(' '),
            }
        }
        s.push_str(rng.pick(vocab));
        if rng.chance(5) {
            s.push_str(rng.pick(vocab));
        }
    }
    s
}

#[test]
fn property_guard_never_lets_digits_units_or_negations_change() {
    let vocab = vocabulary();
    let bilingual = |context: bool| {
        Pipeline::new(NormalizeOptions::default(), context)
            .unwrap()
            .with_term_style(TermStyle::Bilingual)
    };
    let pipelines = [
        Pipeline::new(NormalizeOptions::default(), false).unwrap(),
        Pipeline::new(NormalizeOptions::default(), true).unwrap(),
        bilingual(false),
        bilingual(true),
    ];
    let mut rng = Rng(0x5EED_0F5A_FE00);
    let mut reverted = 0usize;
    for case in 0..3000 {
        let input = random_sentence(&mut rng, &vocab);
        let p = &pipelines[case % pipelines.len()];
        let outcome = p.process(&input);
        let before = signature(&outcome.normalized);
        let after = signature(&outcome.text);
        assert_eq!(
            before.numbers, after.numbers,
            "case {case}: {input:?} -> {:?}",
            outcome.text
        );
        assert_eq!(
            before.negations, after.negations,
            "case {case}: {input:?} -> {:?}",
            outcome.text
        );
        assert!(
            fidelity::check(&before, &after, p.allowed_identifiers()).is_ok(),
            "case {case}: {input:?} -> {:?}",
            outcome.text
        );
        reverted += outcome.guard_events.len();
    }
    // The guard is a backstop: it must not be the normal path.
    assert!(
        reverted < 300,
        "guard reverted {reverted} times in 3000 cases"
    );
}

#[test]
fn property_terminology_alone_never_changes_digits_or_negations() {
    // Without the guard: the matcher's own protections (numeric spans,
    // negation spans, load-time fidelity check) already keep every digit
    // sequence and negation cue.
    let vocab = vocabulary();
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), true);
    engine.load(&builtin_rule_tables().unwrap()).unwrap();
    let mut rng = Rng(0xC0FFEE);
    for case in 0..3000 {
        let input = normalize(&random_sentence(&mut rng, &vocab));
        // Both term styles: bilingual must not duplicate a number or a
        // negation either.
        engine.gloss = case % 2 == 1;
        let out = engine.apply(&input, &[]);
        let digits = |t: &str| -> Vec<String> {
            signature(t).numbers.into_iter().map(|n| n.value).collect()
        };
        assert_eq!(
            digits(&input),
            digits(&out),
            "case {case}: {input:?} -> {out:?}"
        );
        assert_eq!(
            count_negation_cues(&input),
            count_negation_cues(&out),
            "case {case}: {input:?} -> {out:?}"
        );
    }
}

// -- bilingual term style ------------------------------------------------------

#[test]
fn bilingual_terms_next_to_doses_keep_digits_units_and_negations() {
    let p = Pipeline::new(NormalizeOptions::default(), false)
        .unwrap()
        .with_term_style(TermStyle::Bilingual);
    let input = "بیمار آسپرین ۸۰ میلی گرم و دکستروز ۵ درصد در آب دریافت کرد و درد قفسه سینه ندارد";
    let outcome = p.process(input);
    let out = &outcome.text;
    // The term is glossed, the dose right after it is untouched.
    assert!(out.contains("آسپرین (aspirin) 80 میلی گرم"), "{out:?}");
    // A term whose source carries a dose is written once (replace style):
    // glossing it would write «5» twice.
    assert!(out.contains("D5W"), "{out:?}");
    assert!(!out.contains("دکستروز 5 درصد در آب (D5W)"), "{out:?}");
    let before = signature(&outcome.normalized);
    let after = signature(out);
    assert_eq!(before.numbers, after.numbers, "{out:?}");
    assert_eq!(before.negations, after.negations, "{out:?}");
    assert!(fidelity::check(&before, &after, p.allowed_identifiers()).is_ok());
    assert!(
        outcome.guard_events.is_empty(),
        "{:?}",
        outcome.guard_events
    );
}
