//! Medical-safety terminology engine tests — ported from the reference
//! project (deepgram-fa-speech @ `95c36d6c`, `tests/test_terminology.py`,
//! task sections 3 & 9).

use sones::processing::NormalizeOptions;
use sones::processing::normalize::normalize;
use sones::processing::terminology::{
    RuleLoadError, TerminologyEngine, builtin_rule_tables, parse_rules,
};

fn rule(source: &str, target: &str) -> toml::Table {
    let mut t = toml::Table::new();
    t.insert("from".into(), toml::Value::String(source.into()));
    t.insert("to".into(), toml::Value::String(target.into()));
    t
}

fn with(mut t: toml::Table, key: &str, value: toml::Value) -> toml::Table {
    t.insert(key.into(), value);
    t
}

fn engine_with(context: bool, rules: Vec<toml::Table>) -> TerminologyEngine {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), context);
    engine.load(&rules).unwrap();
    engine
}

fn full_engine(context: bool) -> TerminologyEngine {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), context);
    engine.load(&builtin_rule_tables().unwrap()).unwrap();
    engine
}

fn processed(engine: &TerminologyEngine, text: &str) -> String {
    engine.apply(&normalize(text), &[])
}

#[test]
fn dangerous_rule_never_applied_by_default() {
    let engine = engine_with(
        false,
        vec![with(
            rule("ناشتا", "NPO"),
            "category",
            toml::Value::String("unsafe".into()),
        )],
    );
    // The category alone marks the rule dangerous; both shapes are blocked.
    assert_eq!(engine.apply("بیمار ناشتا است", &[]), "بیمار ناشتا است");
}

#[test]
fn context_dependent_rule_disabled_by_default() {
    let engine = engine_with(
        false,
        vec![with(
            with(
                rule("نبض", "HR"),
                "category",
                toml::Value::String("context_dependent".into()),
            ),
            "requires_context",
            toml::Value::Boolean(true),
        )],
    );
    assert_eq!(
        engine.apply("نبض بیمار طبیعی است", &[]),
        "نبض بیمار طبیعی است"
    );
}

#[test]
fn context_dependent_rule_can_be_opted_in() {
    let engine = engine_with(
        true,
        vec![with(
            with(
                rule("نبض", "HR"),
                "category",
                toml::Value::String("context_dependent".into()),
            ),
            "requires_context",
            toml::Value::Boolean(true),
        )],
    );
    assert!(engine.apply("نبض بیمار طبیعی است", &[]).contains("HR"));
}

#[test]
fn safe_lexical_and_abbreviation_rules_apply_by_default() {
    let engine = engine_with(
        false,
        vec![
            with(
                rule("آی سی یو", "ICU"),
                "category",
                toml::Value::String("abbreviation_expansion".into()),
            ),
            with(
                rule("سکته قلبی", "MI"),
                "category",
                toml::Value::String("specialty_terminology".into()),
            ),
        ],
    );
    let result = engine.apply("بیمار در آی سی یو بستری شد و سابقه سکته قلبی دارد", &[]);
    assert!(
        result.contains("ICU") && result.contains("MI"),
        "{result:?}"
    );
}

#[test]
fn numeric_expression_protected_from_terminology_rewrite() {
    // Adversarial rule whose source happens to appear inside a numeric
    // expression; it must not fire there.
    let engine = engine_with(false, vec![rule("mmHg", "REWRITE_UNIT")]);
    assert_eq!(engine.apply("BP 120/80 mmHg", &[]), "BP 120/80 mmHg");
}

#[test]
fn negation_marker_protected_from_terminology_rewrite() {
    let engine = engine_with(false, vec![rule("ندارد", "POSITIVE_FLIP")]);
    assert_eq!(engine.apply("علائم عفونت ندارد", &[]), "علائم عفونت ندارد");
}

#[test]
fn legacy_flat_rules_default_to_specialty_terminology() {
    let rules = parse_rules(&[rule("آی سی یو", "ICU")], &NormalizeOptions::default()).unwrap();
    assert_eq!(rules[0].category, "specialty_terminology");
    assert!(!rules[0].dangerous);
}

#[test]
fn unknown_category_treated_as_context_dependent() {
    let rules = parse_rules(
        &[with(
            rule("x", "Y"),
            "category",
            toml::Value::String("totally_unknown".into()),
        )],
        &NormalizeOptions::default(),
    )
    .unwrap();
    assert_eq!(rules[0].category, "context_dependent");
    assert!(rules[0].requires_context);
}

#[test]
fn rule_count_excludes_dangerous_and_context_dependent_by_default() {
    let engine = engine_with(
        false,
        vec![
            with(
                rule("a", "A"),
                "category",
                toml::Value::String("safe_lexical".into()),
            ),
            with(
                rule("b", "B"),
                "category",
                toml::Value::String("unsafe".into()),
            ),
            with(
                rule("c", "C"),
                "category",
                toml::Value::String("context_dependent".into()),
            ),
        ],
    );
    assert_eq!(engine.rule_count(), 1);
    assert_eq!(engine.total_rule_count(), 3);
}

#[test]
fn empty_terminology_is_noop() {
    let engine = engine_with(false, vec![]);
    assert_eq!(engine.apply("سلام دنیا", &[]), "سلام دنیا");
}

#[test]
fn apply_on_empty_string() {
    let engine = engine_with(false, vec![rule("a", "A")]);
    assert_eq!(engine.apply("", &[]), "");
}

#[test]
fn actual_corrections_table_loads_and_blocks_dangerous_rules() {
    // The shipped data/corrections.toml must classify the known-dangerous
    // generic terms as unsafe/blocked by default.
    let engine = full_engine(false);
    assert_eq!(processed(&engine, "بیمار ناشتا است"), "بیمار ناشتا است");
    assert_eq!(
        processed(&engine, "کاهش وزن داشته است"),
        "کاهش وزن داشته است"
    );
}

#[test]
fn reload_replaces_the_rule_set_instead_of_unioning_it() {
    // Reloading must never keep the previous load's rules live while the
    // engine reports it does not have them.
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), false);
    engine
        .load(&[with(
            rule("آی سی یو", "ICU"),
            "category",
            toml::Value::String("abbreviation_expansion".into()),
        )])
        .unwrap();
    assert_eq!(engine.apply("آی سی یو", &[]), "ICU");

    engine
        .load(&[with(
            rule("بیوپسی", "Biopsy"),
            "category",
            toml::Value::String("abbreviation_expansion".into()),
        )])
        .unwrap();
    assert_eq!(engine.rule_count(), 1);
    assert_eq!(engine.total_rule_count(), 1);
    assert_eq!(
        engine.apply("آی سی یو", &[]),
        "آی سی یو",
        "a dropped rule still fired"
    );
    assert_eq!(engine.apply("بیوپسی", &[]), "Biopsy");
}

#[test]
fn reload_can_narrow_the_rule_set_to_nothing() {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), false);
    engine
        .load(&[with(
            rule("آی سی یو", "ICU"),
            "category",
            toml::Value::String("abbreviation_expansion".into()),
        )])
        .unwrap();
    engine.load(&[]).unwrap();
    assert_eq!(engine.rule_count(), 0);
    assert_eq!(engine.apply("آی سی یو", &[]), "آی سی یو");
}

#[test]
fn reload_after_a_dangerous_rule_is_still_skipped() {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), false);
    engine
        .load(&[with(
            rule("آی سی یو", "ICU"),
            "category",
            toml::Value::String("abbreviation_expansion".into()),
        )])
        .unwrap();
    engine
        .load(&[
            with(
                rule("بیوپسی", "Biopsy"),
                "category",
                toml::Value::String("abbreviation_expansion".into()),
            ),
            with(
                rule("منفی", "مثبت"),
                "dangerous",
                toml::Value::Boolean(true),
            ),
        ])
        .unwrap();
    assert_eq!(engine.rule_count(), 1);
    assert_eq!(engine.total_rule_count(), 2);
    assert_eq!(
        engine.apply("منفی", &[]),
        "منفی",
        "a dangerous rule fired after a reload"
    );
}

#[test]
fn dextrose_rewrite_preserves_separate_numeric_dose() {
    let engine = full_engine(false);
    assert_eq!(
        processed(&engine, "تزریق دکستروز 5 درصد در آب 500 ml"),
        "D5W 500 ml"
    );
}

#[test]
fn partial_overlap_of_a_numeric_span_blocks_even_a_flagged_rule() {
    let engine = engine_with(false, vec![rule("دکستروز 5", "D5").pipe_digits()]);
    assert_eq!(engine.apply("دکستروز 5", &[]), "D5");
    // The source matches, but the protected '5 mg' runs past its end.
    assert_eq!(engine.apply("دکستروز 5 mg", &[]), "دکستروز 5 mg");
}

#[test]
fn numeric_opt_in_cannot_bypass_negation_protection() {
    let engine = engine_with(false, vec![rule("ندارد 5", "D5").pipe_digits()]);
    assert_eq!(engine.apply("ندارد 5", &[]), "ندارد 5");
}

#[test]
fn loader_rejects_numeric_opt_in_without_matching_digit_runs() {
    for (source, target) in [
        ("دکستروز", "D5W"),
        ("دکستروز 5%", "D10W"),
        ("دکستروز 10 و 20", "D1020"),
    ] {
        let raw = with(
            rule(source, target),
            "numeric_in_source",
            toml::Value::Boolean(true),
        );
        let err = parse_rules(&[raw], &NormalizeOptions::default()).unwrap_err();
        assert_eq!(err, RuleLoadError::DigitSequenceMismatch);
        assert!(err.to_string().contains("identical digit sequences"));
    }
}

#[test]
fn loader_rejects_unflagged_digit_bearing_span() {
    let err = parse_rules(&[rule("120", "ONE_TWENTY")], &NormalizeOptions::default()).unwrap_err();
    assert_eq!(err, RuleLoadError::NumericSourceRequiresFlag);
    assert!(err.to_string().contains("numeric_in_source"));
}

#[test]
fn numeric_opt_in_requires_a_boolean() {
    let raw = with(
        rule("دکستروز 5%", "D5W"),
        "numeric_in_source",
        toml::Value::String("false".into()),
    );
    let err = parse_rules(&[raw], &NormalizeOptions::default()).unwrap_err();
    assert_eq!(err, RuleLoadError::NumericInSourceNotBoolean);
    assert!(err.to_string().contains("boolean"));
}

#[test]
fn letter_glued_digit_requires_numeric_opt_in() {
    // After the letter-glued guard, a digit in a Latin term is a protected
    // numeric span.
    let raw = rule("لیزر CO2", "CO2 laser");
    let err = parse_rules(&[raw], &NormalizeOptions::default()).unwrap_err();
    assert_eq!(err, RuleLoadError::NumericSourceRequiresFlag);

    let engine = engine_with(false, vec![rule("لیزر CO2", "CO2 laser").pipe_digits()]);
    assert_eq!(engine.apply("لیزر CO2", &[]), "CO2 laser");
}

#[test]
fn numeric_span_covers_persian_unit_against_terminology_rewrite() {
    let engine = engine_with(false, vec![rule("گرم", "GRAM")]);
    assert_eq!(engine.apply("دکستروز5 گرم", &[]), "دکستروز5 گرم");
}

#[test]
fn arabic_yeh_source_is_not_a_dead_rule_after_parse_time_normalization() {
    let engine = engine_with(
        true,
        vec![with(
            with(
                rule("پايدار", "stable"),
                "category",
                toml::Value::String("context_dependent".into()),
            ),
            "requires_context",
            toml::Value::Boolean(true),
        )],
    );
    assert_eq!(engine.apply("وضعیت پایدار است", &[]), "وضعیت stable است");
}

#[test]
fn non_normalized_target_is_normalized_before_injection() {
    let engine = engine_with(false, vec![rule("باثبات", "پايدار")]);
    assert_eq!(engine.apply("باثبات", &[]), "پایدار");
}

#[test]
fn digit_run_validation_normalizes_both_source_and_target() {
    // Arabic decimal separator and Persian digits in the rule are folded
    // before validation, so the rule matches the normalized transcript.
    let raw = rule("دکستروز 5٫0", "D۵٫۰W").pipe_digits();
    let rules = parse_rules(&[raw], &NormalizeOptions::default()).unwrap();
    assert_eq!(rules[0].source, "دکستروز 5.0");
    assert_eq!(rules[0].target, "D5.0W");

    // Step 1: `D5.0W` implies "5.0 %" (dextrose in water), which this source
    // never dictated, so the fidelity check refuses that rule at load time;
    // the unit-free `D5.0` keeps the source's value and is applied.
    let engine = engine_with(false, vec![rule("دکستروز 5٫0", "D۵٫۰W").pipe_digits()]);
    assert_eq!(engine.apply("دکستروز 5.0", &[]), "دکستروز 5.0");
    let engine = engine_with(false, vec![rule("دکستروز 5٫0", "D۵٫۰").pipe_digits()]);
    assert_eq!(engine.apply("دکستروز 5.0", &[]), "D5.0");
}

#[test]
fn shipped_rule_census_has_no_non_normalized_parsed_entries() {
    let rules = parse_rules(
        &builtin_rule_tables().unwrap(),
        &NormalizeOptions::default(),
    )
    .unwrap();
    assert!(!rules.is_empty());
    // 835 ported rules, minus 3 removed garbage/duplicate sources, plus the
    // 22-rule Phase 5 nursing domain set (854), minus the 14 rules removed
    // and plus the one rule added by the Step 1 audit
    // (docs/rule-audit-2026-12.md); v0.3.1: minus 2 bare SC rules, plus 4
    // frequency rules and 2 keep rules; 2026-12-22: plus «درد قفسه سینه» →
    // `chest pain`.
    assert_eq!(rules.len(), 846);
    assert!(
        rules
            .iter()
            .all(|r| r.source == normalize(&r.source) && r.target == normalize(&r.target))
    );
    assert!(
        rules
            .iter()
            .any(|r| r.source == "پایدار" && r.target == "stable")
    );
}

#[test]
fn flat_correction_pairs_use_normalized_rules() {
    let rules = parse_rules(
        &builtin_rule_tables().unwrap(),
        &NormalizeOptions::default(),
    )
    .unwrap();
    let pairs: Vec<(String, String)> = rules
        .iter()
        .map(|r| (r.source.clone(), r.target.clone()))
        .collect();
    assert!(pairs.contains(&("پایدار".to_string(), "stable".to_string())));
    assert!(
        !pairs
            .iter()
            .any(|(s, t)| s.contains('ي') || t.contains('ي'))
    );
}

#[test]
fn extra_protected_ranges_block_only_the_uncertain_span() {
    let engine = engine_with(
        false,
        vec![
            with(
                rule("آی سی یو", "ICU"),
                "category",
                toml::Value::String("abbreviation_expansion".into()),
            ),
            rule("هایپرتنشن", "hypertension"),
        ],
    );
    let text = "آی سی یو و هایپرتنشن";
    let start = text.find("هایپرتنشن").unwrap();
    let result = engine.apply(text, &[(start, start + "هایپرتنشن".len())]);
    assert_eq!(result, "ICU و هایپرتنشن");
}

#[test]
fn extra_protected_ranges_are_not_bypassed_by_numeric_opt_in() {
    let engine = engine_with(false, vec![rule("دکستروز 5", "D5").pipe_digits()]);
    let text = "دکستروز 5";
    assert_eq!(engine.apply(text, &[]), "D5");
    assert_eq!(engine.apply(text, &[(0, text.len())]), text);
}

/// Builder helper: `numeric_in_source = true` on a raw rule dict.
trait PipeDigits {
    fn pipe_digits(self) -> toml::Table;
}

impl PipeDigits for toml::Table {
    fn pipe_digits(self) -> toml::Table {
        with(self, "numeric_in_source", toml::Value::Boolean(true))
    }
}
