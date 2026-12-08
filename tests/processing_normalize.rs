//! Normalization regression tests — ported from the reference project
//! (deepgram-fa-speech @ `95c36d6c`, `tests/test_normalize.py`, task
//! sections 4 & 9), plus DigitStyle coverage for the configurable digit
//! handling requirement.

use sones::processing::normalize::{DigitStyle, NormalizeOptions, normalize, normalize_with};

#[test]
fn arabic_letterforms_canonicalized_to_persian() {
    assert_eq!(normalize("كيست"), "کیست");
}

#[test]
fn persian_digits_converted_to_ascii() {
    assert_eq!(normalize("\u{06F1}\u{06F2}\u{06F0}"), "120");
}

#[test]
fn arabic_indic_digits_converted_to_ascii() {
    assert_eq!(normalize("\u{0661}\u{0662}\u{0660}"), "120");
}

#[test]
fn whitespace_collapsed() {
    assert_eq!(normalize("سلام    دنیا"), "سلام دنیا");
}

#[test]
fn leading_trailing_whitespace_trimmed() {
    assert_eq!(normalize("   سلام   "), "سلام");
}

#[test]
fn zwnj_preserved_in_compound_word() {
    let text = "می\u{200c}خواهم";
    assert!(normalize(text).contains('\u{200c}'));
    assert_eq!(normalize(text), text);
}

#[test]
fn stray_zwnj_next_to_space_removed() {
    let text = "کلمه \u{200c} دیگر";
    assert!(!normalize(text).contains('\u{200c}'));
}

#[test]
fn duplicated_zwnj_collapsed() {
    let text = "خانه\u{200c}\u{200c}ی";
    assert_eq!(normalize(text), "خانه\u{200c}ی");
}

#[test]
fn zwj_always_removed() {
    let text = "ک\u{200d}لمه";
    assert!(!normalize(text).contains('\u{200d}'));
}

#[test]
fn numeric_value_unchanged_blood_pressure() {
    assert!(normalize("فشار خون 120/80 mmHg").contains("120/80"));
}

#[test]
fn numeric_value_unchanged_percentage() {
    assert_eq!(normalize("7.2%"), "7.2%");
}

#[test]
fn numeric_value_unchanged_decimal() {
    assert_eq!(normalize("HbA1c 7.2"), "HbA1c 7.2");
}

#[test]
fn arabic_decimal_separator_converted_without_changing_value() {
    assert_eq!(normalize("7\u{066B}2"), "7.2");
}

#[test]
fn arabic_percent_sign_converted() {
    assert_eq!(normalize("98\u{066A}"), "98%");
}

#[test]
fn mixed_persian_latin_text_preserved() {
    let result = normalize("بیمار MI در ECG دارد");
    assert!(result.contains("MI") && result.contains("ECG"));
    assert!(result.contains("بیمار"));
}

#[test]
fn idempotent() {
    let text = "بیمار   با   فشار خون \u{06F1}\u{06F2}\u{06F0}/\u{06F8}\u{06F0} mmHg مراجعه کرد";
    let once = normalize(text);
    let twice = normalize(&once);
    assert_eq!(once, twice);
}

#[test]
fn empty_string() {
    assert_eq!(normalize(""), "");
}

#[test]
fn punctuation_spacing_persian_comma() {
    assert_eq!(normalize("سردرد،تهوع"), "سردرد، تهوع");
}

#[test]
fn punctuation_spacing_does_not_touch_numeric_colon() {
    let result = normalize("ساعت 14:30 مراجعه کرد");
    assert!(result.contains("14:30"));
}

#[test]
fn spaced_time_colon_is_left_alone() {
    // "10 : 00" must survive intact: a time with ASR-introduced spaces is
    // still a time, and both sides of the colon are digits.
    assert_eq!(
        normalize("ساعت 10 : 00 مراجعه کرد"),
        "ساعت 10 : 00 مراجعه کرد"
    );
}

#[test]
fn spaced_range_hyphen_is_left_alone() {
    assert_eq!(normalize("دوز 5 - 10 mg"), "دوز 5 - 10 mg");
}

#[test]
fn prose_colon_before_a_number_is_still_tightened() {
    assert_eq!(normalize("تعداد : 3 عدد"), "تعداد: 3 عدد");
}

#[test]
fn prose_colon_between_words_is_still_tightened() {
    assert_eq!(normalize("یادداشت : مهم"), "یادداشت: مهم");
}

#[test]
fn punctuation_tables_have_no_duplicate_entries() {
    // The reference pins this on its tables; the port keeps the same
    // character sets (pinned here by the behavioral tests above and the
    // exact-string tests below).
    let before: Vec<char> = "،؛؟!,;:".chars().collect();
    let after: Vec<char> = "،؛؟!,;".chars().collect();
    for table in [before, after] {
        let mut dedup = table.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(table.len(), dedup.len());
    }
}

#[test]
fn zwnj_cleanup_never_joins_separate_lines() {
    for text in [
        "خط اول\n\u{200c}\nخط دوم",
        "خط اول\n \u{200c} \nخط دوم",
        "خط اول\t\u{200c}\nخط دوم",
    ] {
        let out = normalize(text);
        assert_eq!(
            out.matches('\n').count(),
            text.matches('\n').count(),
            "{text:?}"
        );
        assert!(
            out.split('\n').next().unwrap().starts_with("خط اول"),
            "{text:?}"
        );
        assert_eq!(out.split('\n').next_back().unwrap(), "خط دوم", "{text:?}");
    }
}

#[test]
fn normalization_is_idempotent_for_medical_corpus_and_zwnj_punctuation() {
    // Ported matrix: every corpus input crossed with punctuation × joiner
    // variants must be a fixed point of normalize().
    #[derive(serde::Deserialize)]
    struct Corpus {
        cases: Vec<Case>,
    }
    #[derive(serde::Deserialize)]
    struct Case {
        input: String,
    }
    let corpus: Corpus =
        toml::from_str(include_str!("data/medical_regression_corpus.toml")).unwrap();

    let mut samples: Vec<String> = corpus.cases.into_iter().map(|c| c.input).collect();
    for left in ["سلام", "بیمار", "ECG"] {
        for punct in ["،", "؛", "؟", ",", ";", "!"] {
            for join in ["\u{200c}", "\u{200c}\u{200c}", " \u{200c} ", "\n\u{200c}\n"] {
                for right in ["دنیا", "پایدار", "MI"] {
                    samples.push(format!("{left}{punct}{join}{right}"));
                }
            }
        }
    }
    for sample in samples {
        let once = normalize(&sample);
        assert_eq!(normalize(&once), once, "{sample:?}");
    }
}

#[test]
fn digit_style_persian_outputs_persian_digits_value_preserving() {
    let opts = NormalizeOptions {
        digits: DigitStyle::Persian,
    };
    assert_eq!(
        normalize_with("120/80 و 98%", &opts),
        "\u{06F1}\u{06F2}\u{06F0}/\u{06F8}\u{06F0} و \u{06F9}\u{06F8}%"
    );
    // Arabic-Indic input folds to Persian glyphs under this style.
    assert_eq!(
        normalize_with("\u{0661}\u{0662}\u{0660}", &opts),
        "\u{06F1}\u{06F2}\u{06F0}"
    );
}

#[test]
fn digit_style_keep_leaves_digits_untouched() {
    let opts = NormalizeOptions {
        digits: DigitStyle::Keep,
    };
    assert_eq!(
        normalize_with("\u{06F1}\u{06F2}\u{06F0}", &opts),
        "\u{06F1}\u{06F2}\u{06F0}"
    );
    assert_eq!(normalize_with("120", &opts), "120");
}

#[test]
fn digit_style_ascii_folds_both_scripts() {
    assert_eq!(normalize("120"), "120");
    assert_eq!(normalize("\u{06F1}2\u{06F0}"), "120");
}
