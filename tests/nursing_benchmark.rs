//! The nursing-report benchmark (v0.3.1, `benchmarks/nursing-reports/`).
//!
//! `sentences.toml` is generated from the owner's six nursing report forms
//! (`scripts/build_nursing_benchmark.py`): `text` is what the nurse says,
//! `typed` what Sones must type. With a perfect recognizer the text pipeline
//! must type exactly `typed` for every sentence (punctuation aside), keep every
//! number with its unit and every negation, so the benchmark's end-to-end
//! errors are recognition errors only.

use sones::processing::fidelity::signature;
use sones::processing::{NormalizeOptions, Pipeline, TermStyle};

const SENTENCES: &str = include_str!("../benchmarks/nursing-reports/sentences.toml");
const SOURCE: &str = include_str!("../benchmarks/nursing-reports/source.md");

/// Words for comparison: ZWNJ = space, punctuation dropped (kept inside numbers).
fn words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let between_digits = i > 0
            && i + 1 < chars.len()
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit();
        if c == '\u{200c}' {
            out.push(' ');
        } else if c.is_alphanumeric() || c == '&' || c == '/' || (c == '.' && between_digits) {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().map(str::to_string).collect()
}

#[test]
fn the_source_forms_are_committed() {
    assert_eq!(SOURCE.lines().count(), 305);
    for title in [
        "گزارش پرستاری بدو ورود (ورود به بخش)",
        "گزارش پرستاری بدو ورود (تحویل از شیفت قبل)",
        "گزارش پرستاری حین بستری",
        "گزارش پرستاری زمان ترخیص",
        "گزارش پرستاری چک‌لیست اتاق عمل",
        "گزارش پرستاری ارتوپدی (نمونه تکمیل‌شده)",
    ] {
        assert!(SOURCE.contains(title), "{title}");
    }
}

#[test]
fn perfect_speech_types_the_reference_and_keeps_numbers_and_negations() {
    let table: toml::Table = toml::from_str(SENTENCES).unwrap();
    let items = table["s"].as_array().unwrap();
    assert!(items.len() >= 80, "{}", items.len());
    let p = Pipeline::new(NormalizeOptions::default(), false).unwrap();
    let mut failures = Vec::new();
    for item in items {
        let id = item["id"].as_str().unwrap();
        let said = item["text"].as_str().unwrap();
        let typed = item["typed"].as_str().unwrap();
        let out = p.process(said);
        if words(&out.text) != words(typed) {
            failures.push(format!(
                "{id}:\n  typed:    {typed}\n  pipeline: {}",
                out.text
            ));
        }
        let (a, b) = (signature(&out.normalized), signature(&out.text));
        assert_eq!(a.numbers, b.numbers, "{id}: numbers/units changed");
        assert_eq!(a.negations, b.negations, "{id}: negations changed");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn bilingual_style_keeps_every_number_and_negation() {
    // The opt-in term style (`processing.term_style = "bilingual"`; the
    // default is "replace" since v0.3.3), which `--transcribe` follows.
    let table: toml::Table = toml::from_str(SENTENCES).unwrap();
    let p = Pipeline::new(NormalizeOptions::default(), false)
        .unwrap()
        .with_term_style(TermStyle::Bilingual);
    for item in table["s"].as_array().unwrap() {
        let id = item["id"].as_str().unwrap();
        let out = p.process(item["text"].as_str().unwrap());
        let (a, b) = (signature(&out.normalized), signature(&out.text));
        assert_eq!(a.numbers, b.numbers, "{id}: numbers/units changed");
        assert_eq!(a.negations, b.negations, "{id}: negations changed");
        let typed = item["typed"].as_str().unwrap();
        for n in item["numbers"].as_array().unwrap() {
            let n = n.as_str().unwrap();
            assert!(out.text.contains(n), "{id}: {n} missing in {}", out.text);
            assert!(typed.contains(n), "{id}: {n} missing in the reference");
        }
    }
}
