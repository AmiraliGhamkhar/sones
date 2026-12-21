//! Step 1 matcher behavior on the shipped rules: overlap-aware matching
//! (find all → filter → choose), separator canonicalization (space ≡ ZWNJ,
//! no-separator spellings after non-joining letters), ezafe forms, and the
//! rule-audit fixes.

use sones::processing::fst::{DeterministicFST, Rule};
use sones::processing::normalize::normalize;
use sones::processing::terminology::{TerminologyEngine, builtin_rule_tables};
use sones::processing::{NormalizeOptions, Pipeline};

fn engine(context: bool) -> TerminologyEngine {
    let mut e = TerminologyEngine::new(NormalizeOptions::default(), context);
    e.load(&builtin_rule_tables().unwrap()).unwrap();
    e
}

fn apply(e: &TerminologyEngine, text: &str) -> String {
    e.apply(&normalize(text), &[])
}

fn pairs(rules: &[(&str, &str)]) -> DeterministicFST {
    let mut f = DeterministicFST::new();
    f.load(rules.iter().map(|(s, t)| Rule::new(*s, *t)).collect());
    f
}

// -- overlap-aware matching -----------------------------------------------------

#[test]
fn letter_name_prefix_no_longer_hides_the_term() {
    // Before Step 1 the scanner chose «ای اف» starting inside «برای»,
    // rejected it for the word boundary, and skipped past the real term.
    let e = engine(false);
    assert_eq!(
        apply(&e, "برای اف بی اس نمونه گرفته شد"),
        "برای FBS نمونه گرفته شد"
    );
    assert_eq!(apply(&e, "برای سی آر آی اف اقدام شد"), "برای CRIF اقدام شد");
    assert_eq!(apply(&e, "برای افزایش فشار خون"), "برای HTN");
}

#[test]
fn longest_valid_candidate_wins_over_an_earlier_shorter_one() {
    let f = pairs(&[("a b", "X"), ("b c d", "LONG")]);
    assert_eq!(f.apply("a b c d", &[], true, &[]), "a LONG");
    let f = pairs(&[("a b", "X"), ("b c", "Y")]);
    // Equal length: leftmost wins.
    assert_eq!(f.apply("a b c", &[], true, &[]), "X c");
}

#[test]
fn filtered_candidates_never_block_valid_ones() {
    // The long candidate is protected (negation), so the shorter valid one
    // inside the unprotected part is still applied.
    let f = pairs(&[("درد قفسه سینه ندارد", "WRONG"), ("قفسه سینه", "chest")]);
    let text = "درد قفسه سینه ندارد";
    let start = text.find("ندارد").unwrap();
    assert_eq!(
        f.apply(text, &[(start, text.len())], true, &[]),
        "درد chest ندارد"
    );
}

// -- separator canonicalization -------------------------------------------------

#[test]
fn space_zwnj_and_glued_spellings_match_one_rule() {
    let e = engine(false);
    for text in [
        "بیمار در آی سی یو بستری شد",
        "بیمار در آی\u{200c}سی\u{200c}یو بستری شد",
        "بیمار در آی سی\u{200c}یو بستری شد",
    ] {
        assert_eq!(apply(&e, text), "بیمار در ICU بستری شد", "{text:?}");
    }
    // ZWNJ-only rules (22 before Step 1) now match space-separated speech.
    assert_eq!(apply(&e, "اپی نفرین تزریق شد"), "epinephrine تزریق شد");
    assert_eq!(apply(&e, "زخم\u{200c}بستر دارد"), "pressure injury دارد");
}

#[test]
fn glued_spelling_matches_only_after_a_non_joining_letter() {
    // «آر» ends in «ر» (non-joining): «آرآی» looks the same as «آر‌آی».
    let f = pairs(&[("آر آی", "RI"), ("ان تی", "NT")]);
    assert_eq!(f.apply("آرآی", &[], true, &[]), "RI");
    // «ان» ends in a joining letter: «انتی» is a different written word
    // (it starts «انتی بیوتیک»), so it must not become NT.
    assert_eq!(f.apply("انتی بیوتیک", &[], true, &[]), "انتی بیوتیک");
    assert_eq!(f.apply("ان تی", &[], true, &[]), "NT");
}

#[test]
fn zwnj_compound_is_still_one_word() {
    let e = engine(false);
    // «فشار‌خون‌سیستولیک» matches as a whole; no shorter rule fires inside.
    assert_eq!(apply(&e, "فشار\u{200c}خون\u{200c}سیستولیک بالا"), "SBP بالا");
    let f = pairs(&[("خون", "blood")]);
    assert_eq!(
        f.apply("فشار\u{200c}خون", &[], true, &[]),
        "فشار\u{200c}خون"
    );
}

#[test]
fn persian_target_keeps_its_own_zwnj() {
    // ASR-correction targets are Persian and carry the style-guide ZWNJ.
    let p = Pipeline::new(NormalizeOptions::default(), false).unwrap();
    let out = p.process("قند خون 110 میلی گرم بر دستیلیتر").text;
    assert!(out.contains("دسی\u{200c}لیتر"), "{out:?}");
}

// -- ezafe -------------------------------------------------------------------------

#[test]
fn ezafe_forms_match_and_latin_targets_drop_the_marker() {
    let f = pairs(&[("فشار خون", "BP"), ("معده", "stomach"), ("زانو", "knee")]);
    assert_eq!(f.apply("فشار خونِ بیمار", &[], true, &[]), "BP بیمار");
    assert_eq!(
        f.apply("معده\u{200c}ی بیمار", &[], true, &[]),
        "stomach بیمار"
    );
    assert_eq!(f.apply("معده ی بیمار", &[], true, &[]), "stomach بیمار");
    assert_eq!(f.apply("معدهٔ بیمار", &[], true, &[]), "stomach بیمار");
    assert_eq!(f.apply("زانوی چپ", &[], true, &[]), "knee چپ");
    // Not ezafe: adjective / indefinite «ی» on a consonant-final word, and a
    // longer word.
    let f = pairs(&[("خون", "blood"), ("زانو", "knee")]);
    assert_eq!(f.apply("خونی", &[], true, &[]), "خونی");
    assert_eq!(f.apply("زانویی", &[], true, &[]), "زانویی");
}

#[test]
fn persian_target_keeps_ezafe_with_zwnj() {
    let f = pairs(&[("معدا", "معده")]);
    assert_eq!(
        f.apply("معدای بیمار", &[], true, &[]),
        "معده\u{200c}ی بیمار"
    );
}

// -- rule audit -----------------------------------------------------------------

#[test]
fn normal_saline_and_ns() {
    let e = engine(false);
    assert_eq!(apply(&e, "نرمال سالین"), "normal saline");
    assert_eq!(apply(&e, "نرمال\u{200c}سالین"), "normal saline");
    assert_eq!(apply(&e, "سرم ان اس شروع شد"), "سرم NS شروع شد");
}

#[test]
fn creatine_never_becomes_creatinine() {
    for context in [false, true] {
        let out = apply(&engine(context), "کراتین سرم");
        assert!(!out.contains("Cr"), "context={context}: {out:?}");
    }
    assert_eq!(apply(&engine(true), "کراتینین 1.2"), "Cr 1.2");
}

#[test]
fn removed_garbage_rules_no_longer_fire() {
    let e = engine(true);
    assert_eq!(apply(&e, "Joint حیف"), "Joint حیف");
    assert_eq!(apply(&e, "V/S فوتیدار"), "V/S فوتیدار");
    assert!(!apply(&e, "مفصل حیف").contains("hip"));
    assert_eq!(apply(&e, "مفصل هیپ"), "hip");
}

#[test]
fn ambiguous_two_letter_targets_are_spelled_out() {
    let e = engine(false);
    for (input, expected) in [
        ("دور شکم", "abdominal circumference"),
        ("دور سر", "head circumference"),
        ("دکستروز سالین", "dextrose saline"),
        ("زیر بغل", "axilla"),
        ("آنتی بادی", "antibody"),
    ] {
        assert_eq!(apply(&e, input), expected, "{input:?}");
    }
    // Everyday phrases are no longer rewritten by default.
    assert_eq!(apply(&e, "بعد از ظهر امروز"), "بعد از ظهر امروز");
    assert_eq!(apply(&e, "میانه روز"), "میانه روز");
}

#[test]
fn sc_owner_exception_is_kept() {
    // v0.3.1: a bare route word is written SC only next to a drug, dose or
    // injection (src/processing/context.rs, pipeline stage after terminology);
    // the terminology engine alone leaves it.
    assert_eq!(apply(&engine(false), "تزریق زیر جلدی"), "تزریق زیر جلدی");
    let p = Pipeline::new(NormalizeOptions::default(), false).unwrap();
    assert_eq!(p.process("تزریق زیر جلدی").text, "تزریق SC");
    assert_eq!(
        p.process("آمفیزم زیر جلدی دارد").text,
        "آمفیزم زیر جلدی دارد"
    );
}
