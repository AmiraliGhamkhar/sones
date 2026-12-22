//! Adversarial clinical-safety tests (task requirement: adversarial tests
//! for numbers, medication names, units, negation, abbreviations and mixed
//! Persian-English text). Each test pins one of the binding safety rules
//! against inputs designed to break a naive rewriter.

use sones::processing::Pipeline;
use sones::processing::negation::contains_negation;
use sones::processing::normalize::{DigitStyle, NormalizeOptions, normalize, normalize_with};
use sones::processing::terminology::{TerminologyEngine, builtin_rule_tables};

fn full_pipeline() -> Pipeline {
    Pipeline::new(NormalizeOptions::default(), true).unwrap()
}

fn engine_with(rules: Vec<toml::Table>, context: bool) -> TerminologyEngine {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), context);
    engine.load(&rules).unwrap();
    engine
}

fn rule(source: &str, target: &str) -> toml::Table {
    let mut t = toml::Table::new();
    t.insert("from".into(), toml::Value::String(source.into()));
    t.insert("to".into(), toml::Value::String(target.into()));
    t
}

// -- numbers ---------------------------------------------------------------

#[test]
fn adversarial_measurement_is_never_converted_to_a_diagnosis() {
    // The task invariant, end to end through the full pipeline.
    let outcome =
        full_pipeline().process("فشار خون بیمار \u{06F1}\u{06F4}\u{06F0} روی \u{06F9}\u{06F0} است");
    assert!(!outcome.text.contains("Hypertension"), "{:?}", outcome.text);
    assert!(!outcome.text.contains("HTN"), "{:?}", outcome.text);
    assert!(outcome.text.contains("140 روی 90"), "{:?}", outcome.text);
}

#[test]
fn adversarial_numeric_separators_survive_normalization() {
    // "10 : 00" is a spaced time; tightening it would corrupt the value.
    let outcome = full_pipeline().process("ساعت 10 : 00 مراجعه کرد");
    assert!(outcome.text.contains("10 : 00"), "{:?}", outcome.text);
}

#[test]
fn adversarial_rule_cannot_rewrite_a_number() {
    // A rule whose source is a plain number is rejected at load time; even a
    // flagged one cannot rewrite part of a larger numeric span.
    let engine = engine_with(
        vec![{
            let mut t = rule("دکستروز 5", "D5");
            t.insert("numeric_in_source".into(), toml::Value::Boolean(true));
            t
        }],
        false,
    );
    assert_eq!(engine.apply("دکستروز 5", &[]), "D5"); // whole span -> allowed
    assert_eq!(engine.apply("دکستروز 5 mg", &[]), "دکستروز 5 mg"); // partial -> blocked
}

// -- medication names, doses and frequencies -------------------------------

#[test]
fn adversarial_dose_route_and_frequency_survive_verbatim() {
    let outcome = full_pipeline().process("دوز 500 mg IV هر 8 ساعت q8h دریافت کرد");
    assert!(outcome.text.contains("500 mg IV"), "{:?}", outcome.text);
    assert!(outcome.text.contains("8 ساعت"), "{:?}", outcome.text);
    assert!(outcome.text.contains("q8h"), "{:?}", outcome.text);
}

#[test]
fn adversarial_unit_rule_cannot_fire_inside_a_dose() {
    let engine = engine_with(vec![rule("لیتر", "LITER-WRONG")], false);
    assert_eq!(
        engine.apply("10 میلی لیتر تزریق شد", &[]),
        "10 میلی لیتر تزریق شد"
    );
}

#[test]
fn adversarial_medication_name_rule_cannot_fire_inside_a_dose() {
    let engine = engine_with(vec![rule("mg", "milligram-GONE")], false);
    assert_eq!(engine.apply("500 mg IV", &[]), "500 mg IV");
}

// -- units and expressions -------------------------------------------------

#[test]
fn adversarial_blood_pressure_and_spo2_survive() {
    let outcome = full_pipeline().process("فشار خون 120/80 mmHg و SpO2 98%");
    assert!(outcome.text.contains("120/80 mmHg"), "{:?}", outcome.text);
    assert!(outcome.text.contains("98%"), "{:?}", outcome.text);
}

#[test]
fn adversarial_percent_rule_cannot_fire_inside_spo2() {
    let engine = engine_with(vec![rule("درصد", "PERCENT-GONE")], false);
    assert_eq!(engine.apply("اشباع 98 درصد", &[]), "اشباع 98 درصد");
}

// -- negation --------------------------------------------------------------

#[test]
fn adversarial_rule_cannot_flip_a_negation() {
    let engine = engine_with(
        vec![
            rule("ندارد", "HAS"),
            rule("نشد", "WAS"),
            rule("منفی", "POSITIVE"),
            rule("بدون", "WITH"),
        ],
        true,
    );
    for text in ["تب ندارد", "توده مشاهده نشد", "تست منفی است", "بدون علامت"]
    {
        assert_eq!(engine.apply(text, &[]), text, "{text:?}");
        assert!(contains_negation(&engine.apply(text, &[])), "{text:?}");
    }
}

#[test]
fn adversarial_negation_survives_the_full_pipeline() {
    for text in [
        "بیمار درد نداشت",
        "MI رد می\u{200c}شود",
        "هیچ شکستگی دیده نشد",
    ] {
        let outcome = full_pipeline().process(text);
        assert!(
            contains_negation(&outcome.text),
            "{text:?} -> {:?}",
            outcome.text
        );
    }
}

// -- abbreviations ---------------------------------------------------------

#[test]
fn adversarial_abbreviation_cannot_fire_inside_a_larger_word() {
    // The `مش` -> `Mesh` class of corruption: word boundaries are required.
    let engine = engine_with(
        vec![
            rule("مش", "Mesh"),
            rule("پا", "Foot"),
            rule("دست", "Hand"),
            rule("امی", "MI"),
            rule("دما", "T"),
        ],
        true,
    );
    for (input, expected) in [
        ("مشکل", "مشکل"),
        ("پاسخ", "پاسخ"),
        ("دستگاه", "دستگاه"),
        ("امید", "امید"),
        // Step 1: «دمای» is the ezafe form of «دما» (a glued «ی» after a
        // final «ا»), so it is the same word and does match; the adjective
        // / indefinite «دمایی» is a longer word and does not.
        ("دمای", "T"),
        ("دمایی", "دمایی"),
    ] {
        assert_eq!(engine.apply(input, &[]), expected, "{input:?}");
    }
}

#[test]
fn adversarial_abbreviation_expansion_is_deterministic() {
    let outcome = full_pipeline().process("بیمار در آی سی یو بستری شد");
    assert!(outcome.text.contains("ICU"), "{:?}", outcome.text);
    assert_eq!(
        outcome.text,
        full_pipeline().process("بیمار در آی سی یو بستری شد").text
    );
}

// -- mixed Persian-English text -------------------------------------------

#[test]
fn adversarial_mixed_text_keeps_logical_order_and_never_welds_scripts() {
    for text in [
        "MI در ECG مشاهده شد",
        "فشار خون 120/80 mmHg",
        "بیمار CT scan normal",
        "HbA1c برابر 7.2 درصد است",
    ] {
        let outcome = full_pipeline().process(text);
        // Logical order is the canonical form (view.logical == processed text).
        assert_eq!(outcome.view.logical, outcome.text, "{text:?}");
        // Injected adds at most one leading mark and nothing else.
        let stripped = outcome
            .view
            .injected
            .trim_start_matches(['\u{200e}', '\u{200f}']);
        assert_eq!(stripped, outcome.text, "{text:?}");
        // No rewrite may weld Latin script into a Persian word.
        let original_tokens: std::collections::HashSet<String> = normalize(text)
            .split_whitespace()
            .map(|t| t.to_string())
            .collect();
        for token in outcome.text.split_whitespace() {
            let has_persian = token
                .chars()
                .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
            let has_latin = token.chars().any(|c| c.is_ascii_alphabetic());
            if has_persian && has_latin && !original_tokens.contains(token) {
                panic!("{text:?}: welded token {token:?} in {:?}", outcome.text);
            }
        }
    }
}

// -- global safety rules ---------------------------------------------------

#[test]
fn unsafe_rules_never_apply_even_with_context_enabled() {
    let outcome = full_pipeline().process("بیمار ناشتا است و کاهش وزن داشته است");
    assert!(!outcome.text.contains("NPO"), "{:?}", outcome.text);
    assert!(!outcome.text.contains("DC"), "{:?}", outcome.text);
}

#[test]
fn full_pipeline_is_deterministic_across_repeated_runs() {
    let pipeline = full_pipeline();
    let text = "بیمار سابقه سکته قلبی دارد، فشار خون 120/80 mmHg و دوز 5 mg IV q8h";
    let first = pipeline.process(text);
    for _ in 0..16 {
        let again = pipeline.process(text);
        assert_eq!(again.text, first.text);
        assert_eq!(again.normalized, first.normalized);
        assert_eq!(again.view, first.view);
    }
}

#[test]
fn uncertain_text_is_preserved_rather_than_guessed() {
    // Ambiguous everyday words that MIGHT be clinical stay verbatim unless
    // the deployment opts into the reviewed context-dependent rules.
    for text in ["کلیه بررسی شد", "رحم بررسی شد", "نمونه بررسی شد"]
    {
        let outcome = full_pipeline().process(text);
        // Default engines (context off) preserve them.
        let default = Pipeline::new(NormalizeOptions::default(), false).unwrap();
        let preserved = default.process(text);
        assert_eq!(preserved.text, normalize(text), "{text:?}");
        // And even the opt-in engine never invents a diagnosis from a
        // measurement-like statement.
        assert!(!outcome.text.contains("Hypertension"));
    }
}

#[test]
fn digit_styles_never_change_numeric_value() {
    let text = "دوز 500 میلی\u{200c}گرم و 7.2 درصد";
    for style in [DigitStyle::Ascii, DigitStyle::Persian, DigitStyle::Keep] {
        let opts = NormalizeOptions { digits: style };
        let out = normalize_with(text, &opts);
        // Value digits 500 / 7.2 are present in some glyph form.
        let digits: String = out
            .chars()
            .filter_map(|c| match c {
                '0'..='9' => Some(c),
                '\u{06F0}'..='\u{06F9}' => char::from_u32('0' as u32 + (c as u32 - 0x06F0)),
                '\u{0660}'..='\u{0669}' => char::from_u32('0' as u32 + (c as u32 - 0x0660)),
                _ => None,
            })
            .collect();
        assert!(digits.contains("500"), "{style:?}: {out:?}");
        assert!(digits.contains("72"), "{style:?}: {out:?}");
    }
}

#[test]
fn shipped_table_loads_with_context_opt_in_without_errors() {
    // The reviewed opt-in deployment (README configuration) must load the
    // whole shipped table cleanly and stay auditable.
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), true);
    let loaded = engine.load(&builtin_rule_tables().unwrap()).unwrap();
    // 854 before the Step 1 audit (docs/rule-audit-2026-12.md): 14 removed,
    // 1 added; v0.3.1: 2 bare «زیرجلدی» / «زیر جلدی» → SC rules removed
    // (context stage), 4 frequency rules and the «پی او تو» / «جوراب واریس» keep rules added;
    // 2026-12-22: «درد قفسه سینه» → `chest pain` added.
    assert_eq!(engine.total_rule_count(), 846);
    assert_eq!(loaded.skipped_dangerous, 3);
    // Every applied rule passes the fidelity check (no rule is refused).
    assert!(
        loaded.fidelity_rejected.is_empty(),
        "{:?}",
        loaded.fidelity_rejected
    );
    assert_eq!(engine.rule_count(), 846 - 3);
}
