//! Style regression corpus (Phase 6): cardiology, endocrine, respiratory,
//! nursing vital signs, medication orders and mixed Persian/English
//! sentences through the full text pipeline.
//!
//! Every case must produce its pinned `expected` text, and — independently
//! of the pin, so a careless re-pin cannot hide it — must keep every number
//! digit for digit and every negation marker.

use std::collections::BTreeMap;

use sones::processing::negation::NEGATION_MARKERS;
use sones::processing::{NormalizeOptions, Pipeline};

#[derive(serde::Deserialize)]
struct Corpus {
    cases: Vec<Case>,
}

#[derive(serde::Deserialize)]
struct Case {
    id: String,
    domain: String,
    input: String,
    expected: String,
    #[serde(default)]
    negations: Vec<String>,
    #[serde(default)]
    output_numbers: Option<Vec<String>>,
    #[serde(default)]
    must_contain: Vec<String>,
}

const DOMAINS: &[&str] = &[
    "cardiology",
    "endocrine",
    "respiratory",
    "nursing_vitals",
    "medication",
    "mixed",
];

/// English negation cues counted next to the Persian markers.
const EN_NEGATIONS: &[&str] = &["no", "not", "denies", "without", "never"];

fn corpus() -> Corpus {
    toml::from_str(include_str!("data/style_regression_corpus.toml")).unwrap()
}

fn pipeline() -> Pipeline {
    Pipeline::new(NormalizeOptions::default(), false).unwrap()
}

/// Persian and Arabic-Indic digits to ASCII; everything else unchanged.
fn ascii_digits(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{06F0}'..='\u{06F9}' => char::from(b'0' + (c as u32 - 0x06F0) as u8),
            '\u{0660}'..='\u{0669}' => char::from(b'0' + (c as u32 - 0x0660) as u8),
            _ => c,
        })
        .collect()
}

/// Numbers in `text` in order (`120/80`, `38.5`), skipping digits that
/// belong to a Latin symbol (`SpO2`, `HbA1c`, `D5W`).
fn numbers(text: &str) -> Vec<String> {
    let chars: Vec<char> = ascii_digits(text).chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() && (i == 0 || !chars[i - 1].is_ascii_alphanumeric()) {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || (matches!(chars[i], '.' | '/')
                        && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit())))
            {
                i += 1;
            }
            out.push(chars[start..i].iter().collect());
        } else if chars[i].is_ascii_digit() {
            // Digit inside a symbol: skip the whole alphanumeric run.
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Occurrences of every negation cue: Persian markers as substrings,
/// English cues as whole words (case-insensitive).
fn negation_counts(text: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    let compact = text.replace('\u{200C}', " ");
    for marker in NEGATION_MARKERS {
        let marker = marker.replace('\u{200C}', " ");
        let n = compact.matches(marker.as_str()).count();
        if n > 0 {
            counts.insert(marker, n);
        }
    }
    for word in compact
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
    {
        if EN_NEGATIONS.contains(&word.as_str()) {
            *counts.entry(word).or_default() += 1;
        }
    }
    counts
}

#[test]
fn corpus_covers_every_domain() {
    let corpus = corpus();
    for domain in DOMAINS {
        let n = corpus.cases.iter().filter(|c| c.domain == *domain).count();
        assert!(n >= 10, "domain {domain} has only {n} cases (need >= 10)");
    }
    for case in &corpus.cases {
        assert!(
            DOMAINS.contains(&case.domain.as_str()),
            "{}: unknown domain {}",
            case.id,
            case.domain
        );
    }
    let mut ids: Vec<&str> = corpus.cases.iter().map(|c| c.id.as_str()).collect();
    ids.sort_unstable();
    let before = ids.len();
    ids.dedup();
    assert_eq!(before, ids.len(), "duplicate case ids");
}

#[test]
fn corpus_outputs_match_expected() {
    let pipeline = pipeline();
    let mut failures = Vec::new();
    for case in corpus().cases {
        let got = pipeline.process(&case.input).text;
        if got != case.expected {
            failures.push(format!(
                "{}:\n  input:    {:?}\n  expected: {:?}\n  got:      {:?}",
                case.id, case.input, case.expected, got
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn corpus_preserves_every_number() {
    let pipeline = pipeline();
    for case in corpus().cases {
        let got = pipeline.process(&case.input).text;
        let want = case
            .output_numbers
            .clone()
            .unwrap_or_else(|| numbers(&case.input));
        assert_eq!(
            numbers(&got),
            want,
            "{}: numbers changed in {got:?}",
            case.id
        );
        // The pin itself must agree, so a re-pin cannot drop a number.
        assert_eq!(numbers(&case.expected), want, "{}: pinned text", case.id);
        for needle in &case.must_contain {
            assert!(
                got.contains(needle.as_str()),
                "{}: {needle:?} missing",
                case.id
            );
        }
    }
}

#[test]
fn corpus_preserves_every_negation() {
    let pipeline = pipeline();
    let mut negated = 0;
    for case in corpus().cases {
        let got = pipeline.process(&case.input).text;
        let before = negation_counts(&case.input);
        if !before.is_empty() {
            negated += 1;
        }
        assert_eq!(
            negation_counts(&got),
            before,
            "{}: negation cues changed in {got:?}",
            case.id
        );
        assert_eq!(
            negation_counts(&case.expected),
            before,
            "{}: pinned text",
            case.id
        );
        for phrase in &case.negations {
            assert!(
                got.contains(phrase.as_str()),
                "{}: negation {phrase:?} missing from {got:?}",
                case.id
            );
        }
    }
    assert!(
        negated >= 15,
        "corpus needs >= 15 negated cases, has {negated}"
    );
}

#[test]
fn number_scanner_skips_symbol_digits() {
    assert_eq!(numbers("SpO2 94 و HbA1c 7.2"), vec!["94", "7.2"]);
    assert_eq!(numbers("BP 120/80 mmHg"), vec!["120/80"]);
    assert_eq!(numbers("فشار ۱۱۰ روی ۷۰"), vec!["110", "70"]);
    assert_eq!(numbers("D5W 500"), vec!["500"]);
    assert_eq!(numbers("q8h 5mg"), vec!["5"]);
}
