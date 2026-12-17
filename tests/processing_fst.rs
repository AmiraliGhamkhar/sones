//! Deterministic longest-match FST correctness tests — ported from the
//! reference project (deepgram-fa-speech @ `95c36d6c`, `tests/test_fst.py`,
//! task section 2 & 9).

use sones::processing::fst::{DeterministicFST, Rule};

fn load_pairs(pairs: &[(&str, &str)]) -> DeterministicFST {
    let mut fst = DeterministicFST::new();
    fst.load(pairs.iter().map(|(s, t)| Rule::new(*s, *t)).collect());
    fst
}

#[test]
fn longest_match_wins_over_shorter_prefix() {
    let fst = load_pairs(&[("آی", "X"), ("آی سی یو", "ICU")]);
    assert_eq!(fst.apply("آی سی یو", &[], false, &[]), "ICU");
}

#[test]
fn longest_match_classic_aho_corasick_example() {
    let fst = load_pairs(&[("he", "HE"), ("her", "HER"), ("here", "HERE")]);
    assert_eq!(fst.apply("he here her", &[], false, &[]), "HE HERE HER");
}

#[test]
fn overlapping_rules_prefer_longest_at_each_position() {
    let fst = load_pairs(&[("ab", "SHORT"), ("abc", "LONG")]);
    assert_eq!(fst.apply("xabcy", &[], false, &[]), "xLONGy");
    assert_eq!(fst.apply("xaby", &[], false, &[]), "xSHORTy");
}

#[test]
fn prefix_rule_and_suffix_rule_do_not_interfere() {
    let fst = load_pairs(&[("pre", "PRE-"), ("fix", "-FIX")]);
    assert_eq!(fst.apply("prefix", &[], false, &[]), "PRE--FIX");
}

#[test]
fn adjacent_rules_both_apply() {
    let fst = load_pairs(&[("foo", "F"), ("bar", "B")]);
    assert_eq!(fst.apply("foobar", &[], false, &[]), "FB");
    assert_eq!(fst.apply("foo bar", &[], false, &[]), "F B");
}

#[test]
fn repeated_rule_applies_each_occurrence() {
    let fst = load_pairs(&[("aa", "A")]);
    assert_eq!(fst.apply("aaaa", &[], false, &[]), "AA");
    let fst2 = load_pairs(&[("ab", "X")]);
    assert_eq!(fst2.apply("abab", &[], false, &[]), "XX");
}

#[test]
fn persian_zwnj_variants() {
    let fst = load_pairs(&[("سی\u{200c}سی\u{200c}یو", "CCU")]);
    assert_eq!(fst.apply("سی\u{200c}سی\u{200c}یو", &[], false, &[]), "CCU");
    // Step 1 separator canonicalization: ZWNJ and space are the same
    // separator for matching, so the space-separated spelling ASR often
    // writes matches the ZWNJ rule too (previously it did not, and 22
    // ZWNJ-only rules missed spoken input). «سی» ends in a joining letter,
    // so the glued «سیسییو» is a different written word and still does not.
    let fst = load_pairs(&[("سی\u{200c}سی\u{200c}یو", "CCU")]);
    assert_eq!(fst.apply("سی سی یو", &[], false, &[]), "CCU");
    assert_eq!(fst.apply("سیسییو", &[], false, &[]), "سیسییو");
}

#[test]
fn mixed_persian_english_input() {
    let fst = load_pairs(&[("سکته قلبی", "MI"), ("نوار قلب", "ECG")]);
    let text = "بیمار سابقه سکته قلبی دارد و نوار قلب گرفته شد";
    let result = fst.apply(text, &[], false, &[]);
    assert!(result.contains("MI"));
    assert!(result.contains("ECG"));
    assert!(!result.contains("سکته قلبی"));
}

#[test]
fn no_match_input_is_unchanged() {
    let fst = load_pairs(&[("آی سی یو", "ICU")]);
    let text = "این یک جمله بدون هیچ اصطلاح پزشکی است";
    assert_eq!(fst.apply(text, &[], false, &[]), text);
}

#[test]
fn empty_text_and_unready_fst() {
    let fst = DeterministicFST::new();
    assert_eq!(fst.apply("", &[], false, &[]), "");
    // Not loaded yet -> passthrough.
    assert_eq!(fst.apply("hello", &[], false, &[]), "hello");
}

#[test]
fn deterministic_regardless_of_rule_insertion_order() {
    let pairs_a = [("آی سی یو", "ICU"), ("آی", "X"), ("سی یو", "Y")];
    let pairs_b = [("سی یو", "Y"), ("آی", "X"), ("آی سی یو", "ICU")];
    let fst_a = load_pairs(&pairs_a);
    let fst_b = load_pairs(&pairs_b);
    let text = "آی سی یو و آی و سی یو";
    assert_eq!(
        fst_a.apply(text, &[], false, &[]),
        fst_b.apply(text, &[], false, &[])
    );
}

#[test]
fn duplicate_source_conflict_resolved_deterministically() {
    let mut fst = DeterministicFST::new();
    let result = fst.load(vec![Rule::new("x", "B"), Rule::new("x", "A")]);
    assert!(!result.conflicts.is_empty());
    assert_eq!(result.conflicts[0].0, "x");
    assert_eq!(fst.apply("x", &[], false, &[]), "A");
}

#[test]
fn empty_source_rules_are_skipped() {
    let mut fst = DeterministicFST::new();
    let result = fst.load(vec![
        Rule::new("", "SHOULD_NOT_APPEAR"),
        Rule::new("a", "A"),
    ]);
    assert_eq!(result.empty_sources_skipped, 1);
    assert_eq!(fst.apply("a", &[], false, &[]), "A");
}

#[test]
fn protected_ranges_prevent_rewriting() {
    let fst = load_pairs(&[("120", "ONE_TWENTY")]);
    let text = "BP 120/80";
    // Protect the whole numeric expression ("120/80" at bytes 3..9).
    let protected = [(3, 9)];
    assert_eq!(fst.apply(text, &protected, false, &[]), text);
}

#[test]
fn rule_count_reflects_deduplicated_sources() {
    let mut fst = DeterministicFST::new();
    let result = fst.load(vec![
        Rule::new("a", "A"),
        Rule::new("a", "A"),
        Rule::new("b", "B"),
    ]);
    assert_eq!(result.rules_loaded, 2);
    assert_eq!(fst.rule_count(), 2);
}

#[test]
fn word_boundaries_are_not_required_by_default() {
    let fst = load_pairs(&[("ab", "X")]);
    assert_eq!(fst.apply("zabz", &[], false, &[]), "zXz");
}

#[test]
fn require_word_boundaries_rejects_a_match_inside_a_longer_word() {
    let fst = load_pairs(&[("ab", "X")]);
    assert_eq!(fst.apply("zabz", &[], true, &[]), "zabz");
    assert_eq!(fst.apply("ab", &[], true, &[]), "X");
    assert_eq!(fst.apply("z ab z", &[], true, &[]), "z X z");
}

#[test]
fn require_word_boundaries_accepts_punctuation_and_string_ends() {
    let fst = load_pairs(&[("قلب", "Heart")]);
    for text in ["قلب", "قلب.", "(قلب)", "قلب،", "و قلب"] {
        assert!(
            fst.apply(text, &[], true, &[]).contains("Heart"),
            "{text:?}"
        );
    }
}

#[test]
fn require_word_boundaries_treats_a_zwnj_compound_as_one_word() {
    // A ZWNJ joins Persian words; it is not a boundary. میلی‌جیوه is one
    // unit, so a rule for its second half must not fire.
    let fst = load_pairs(&[("جیوه", "Mercury")]);
    assert_eq!(
        fst.apply("میلی\u{200c}جیوه", &[], true, &[]),
        "میلی\u{200c}جیوه"
    );
    assert_eq!(fst.apply("میلی جیوه", &[], true, &[]), "میلی Mercury");
}

#[test]
fn require_word_boundaries_counts_persian_digits_as_word_characters() {
    let fst = load_pairs(&[("دوز", "Dose")]);
    assert_eq!(fst.apply("دوز\u{06F5}", &[], true, &[]), "دوز\u{06F5}");
    assert_eq!(fst.apply("دوز \u{06F5}", &[], true, &[]), "Dose \u{06F5}");
}

#[test]
fn require_word_boundaries_still_honours_protected_ranges() {
    let fst = load_pairs(&[("120", "ONE_TWENTY")]);
    assert_eq!(fst.apply("BP 120", &[(3, 6)], true, &[]), "BP 120");
}

#[test]
fn numeric_ranges_block_unflagged_rules() {
    let fst = load_pairs(&[("mmHg", "REWRITE_UNIT")]);
    let text = "BP 120/80 mmHg";
    let numeric = sones::processing::numbers::find_numeric_spans(text)
        .into_iter()
        .map(|s| (s.start, s.end))
        .collect::<Vec<_>>();
    assert_eq!(fst.apply(text, &[], true, &numeric), text);
}
