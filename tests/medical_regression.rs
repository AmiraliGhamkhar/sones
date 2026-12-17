//! Medical regression corpus runner — ported from the reference project
//! (deepgram-fa-speech @ `95c36d6c`, files
//! `tests/regression/test_medical_cases.py`,
//! `tests/fixtures/medical_regression_corpus.yaml` and
//! `tests/fixtures/medical_regression_baseline.json`; task sections 9 & 18).
//!
//! Ported scope note: the reference also runs the mixed-script-welding
//! invariant over `data/keyterms/*.yaml`, which is cloud-STT hint data and is
//! deliberately NOT part of this Rust port. The invariant here runs over the
//! phrases the ported rule data actually contains (every shipped rule source)
//! instead.

use std::collections::{HashMap, HashSet};

use sones::processing::NormalizeOptions;
use sones::processing::negation::contains_negation;
use sones::processing::normalize::normalize;
use sones::processing::terminology::{TerminologyEngine, builtin_rule_tables};

#[derive(serde::Deserialize)]
struct Corpus {
    cases: Vec<Case>,
    baseline: HashMap<String, String>,
}

#[derive(serde::Deserialize)]
struct Case {
    id: String,
    input: String,
    #[serde(default)]
    must_contain: Vec<String>,
    #[serde(default)]
    must_not_contain: Vec<String>,
    #[serde(default)]
    preserves_negation: bool,
    #[serde(default)]
    persian_digits_input: Option<String>,
    #[serde(default)]
    expected: Option<String>,
}

fn corpus() -> Corpus {
    toml::from_str(include_str!("data/medical_regression_corpus.toml")).unwrap()
}

fn engine(context: bool) -> TerminologyEngine {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), context);
    engine.load(&builtin_rule_tables().unwrap()).unwrap();
    engine
}

fn process(engine: &TerminologyEngine, text: &str) -> String {
    engine.apply(&normalize(text), &[])
}

/// Whitespace tokens carrying both Persian and Latin letters.
fn mixed_script_tokens(text: &str) -> HashSet<String> {
    text.split_whitespace()
        .filter(|token| {
            token
                .chars()
                .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
                && token.chars().any(|c| c.is_ascii_alphabetic())
        })
        .map(|t| t.to_string())
        .collect()
}

#[test]
fn regression_cases_hold() {
    let corpus = corpus();
    let engine = engine(false);
    for case in &corpus.cases {
        let result = process(&engine, &case.input);
        for expected in &case.must_contain {
            assert!(
                result.contains(expected.as_str()),
                "{}: expected {expected:?} in {result:?}",
                case.id
            );
        }
        for forbidden in &case.must_not_contain {
            assert!(
                !result.contains(forbidden.as_str()),
                "{}: forbidden {forbidden:?} found in {result:?}",
                case.id
            );
        }
        if case.preserves_negation {
            assert!(contains_negation(&case.input), "{}", case.id);
            assert!(contains_negation(&result), "{}", case.id);
        }
    }
}

#[test]
fn no_rewrite_welds_latin_onto_a_persian_word() {
    // A rewrite may replace a whole word, but it may never weld Latin script
    // onto the middle of a Persian one (the `مش` -> `Mesh` inside `مشاهده`
    // class of corruption). Checked under both engine configurations.
    let corpus = corpus();
    for context in [false, true] {
        let engine = engine(context);
        for case in &corpus.cases {
            let original = normalize(&case.input);
            let result = process(&engine, &case.input);
            let before = mixed_script_tokens(&original);
            let after = mixed_script_tokens(&result);
            let introduced: Vec<&String> = after.difference(&before).collect();
            assert!(
                introduced.is_empty(),
                "{} (context={context}): a rule matched inside a word -- {introduced:?} in {result:?}",
                case.id
            );
        }
    }
}

#[test]
fn no_rule_source_welds_latin_onto_a_persian_word() {
    // Same invariant over every phrase the shipped rule data declares (the
    // ported stand-in for the reference's keyterm data).
    let rules = builtin_rule_tables().unwrap();
    for context in [false, true] {
        let engine = engine(context);
        let mut offenders = Vec::new();
        for raw in &rules {
            let phrase = raw.get("from").and_then(|v| v.as_str()).unwrap();
            let result = process(&engine, phrase);
            let before = mixed_script_tokens(&normalize(phrase));
            let after = mixed_script_tokens(&result);
            let introduced: Vec<&String> = after.difference(&before).collect();
            if !introduced.is_empty() {
                offenders.push((phrase.to_string(), result.clone(), introduced.len()));
            }
        }
        assert!(
            offenders.is_empty(),
            "context={context}: {} rule sources corrupted, e.g. {offenders:?}",
            offenders.len()
        );
    }
}

#[test]
fn corpus_is_non_trivial() {
    assert!(corpus().cases.len() >= 15);
}

#[test]
fn each_dextrose_rule_rewrites_ascii_and_persian_digits() {
    let corpus = corpus();
    let dextrose: Vec<&Case> = corpus
        .cases
        .iter()
        .filter(|c| c.persian_digits_input.is_some())
        .collect();
    assert_eq!(dextrose.len(), 8);
    let engine = engine(false);
    for case in dextrose {
        let expected = case.expected.as_deref().unwrap();
        assert_eq!(process(&engine, &case.input), expected, "{}", case.id);
        assert_eq!(
            process(&engine, case.persian_digits_input.as_deref().unwrap()),
            expected,
            "{}",
            case.id
        );
    }
}

#[test]
fn original_non_dextrose_corpus_is_byte_identical() {
    // Captured from the 21 original cases before the numeric-rule opt-in.
    let corpus = corpus();
    let unaffected: Vec<&Case> = corpus
        .cases
        .iter()
        .filter(|c| !normalize(&c.input).contains("دکستروز"))
        // Step 1 cases carry must_contain / must_not_contain, not baselines.
        .filter(|c| !c.id.starts_with("s1_"))
        .collect();
    let ids: HashSet<&String> = unaffected.iter().map(|c| &c.id).collect();
    let baseline_ids: HashSet<&String> = corpus.baseline.keys().collect();
    assert_eq!(ids, baseline_ids);
    let engine = engine(false);
    for case in unaffected {
        assert_eq!(
            process(&engine, &case.input),
            corpus.baseline[&case.id],
            "{}",
            case.id
        );
    }
}
