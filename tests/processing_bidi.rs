//! Mixed RTL/LTR handling tests — ported from the reference project
//! (deepgram-fa-speech @ `95c36d6c`, `tests/test_bidi.py`, task section 5).

use sones::processing::bidi::{
    base_direction, build_transcript_view, has_ltr_content, has_rtl_content, is_mixed_direction,
    to_display, to_injected,
};

const LRM: char = '\u{200e}';
const RLM: char = '\u{200f}';

fn mark_count(text: &str) -> usize {
    text.chars().filter(|c| *c == LRM || *c == RLM).count()
}

#[test]
fn base_direction_rtl_when_persian_leads() {
    assert_eq!(base_direction("فشار خون 120/80 mmHg"), "rtl");
}

#[test]
fn base_direction_uses_persian_majority_when_latin_leads() {
    assert_eq!(base_direction("MI در ECG مشاهده شد"), "rtl");
}

#[test]
fn base_direction_ltr_for_pure_numbers() {
    assert_eq!(base_direction("120/80"), "ltr");
}

#[test]
fn is_mixed_direction_detects_combination() {
    assert!(is_mixed_direction("HbA1c برابر 7.2 درصد است"));
    assert!(is_mixed_direction("TKA سمت راست"));
}

#[test]
fn pure_persian_is_not_mixed() {
    assert!(!is_mixed_direction("بیمار سابقه سکته قلبی دارد"));
}

#[test]
fn pure_english_is_not_mixed() {
    assert!(!is_mixed_direction("patient has stable vitals"));
}

#[test]
fn logical_text_is_never_reordered() {
    for text in [
        "فشار خون 120/80 mmHg",
        "MI در ECG مشاهده شد",
        "HbA1c برابر 7.2 درصد است",
        "TKA سمت راست",
    ] {
        let view = build_transcript_view(text);
        assert_eq!(view.logical, text);
    }
}

#[test]
fn injected_preserves_logical_order_content() {
    let text = "فشار خون 120/80 mmHg";
    let injected = to_injected(text);
    let stripped = injected.trim_start_matches([LRM, RLM]);
    assert_eq!(stripped, text);
    assert!(injected.contains("120/80"));
    assert!(injected.contains("mmHg"));
}

#[test]
fn injected_does_not_wrap_whole_string_in_embedding() {
    let injected = to_injected("فشار خون 120/80 mmHg");
    assert!(!injected.contains('\u{202b}'), "RLE"); // RLE
    assert!(!injected.contains('\u{202c}'), "PDF"); // PDF
}

#[test]
fn injected_adds_single_leading_mark_only_once() {
    let injected = to_injected("فشار خون 120/80 mmHg");
    assert_eq!(mark_count(&injected), 1);
}

#[test]
fn injected_idempotent_on_already_marked_text() {
    let text = "\u{200f}فشار خون";
    assert_eq!(to_injected(text), text);
}

#[test]
fn has_rtl_and_ltr_content_flags() {
    let text = "MI در ECG مشاهده شد";
    assert!(has_rtl_content(text));
    assert!(has_ltr_content(text));
}

#[test]
fn empty_text() {
    let view = build_transcript_view("");
    assert_eq!(view.logical, "");
    assert_eq!(view.display, "");
    assert_eq!(view.injected, "");
}

#[test]
fn base_direction_counts_strong_characters() {
    for (text, expected) in [
        // Persian-dominant medical dictation often begins with a Latin drug
        // name, abbreviation or lab marker.
        ("MI در ECG مشاهده شد", "rtl"),
        ("TKA سمت راست انجام شد", "rtl"),
        ("Aspirin برای بیمار تجویز شد", "rtl"),
        ("HbA1c برابر 7.2 درصد است", "rtl"),
        // A Persian lead does not force RTL when the sentence is Latin-dominant.
        ("بیمار CT scan normal", "ltr"),
        ("فشار خون 120/80 mmHg", "rtl"),
        ("بیمار سابقه سکته قلبی دارد", "rtl"),
        ("patient has stable vitals", "ltr"),
        // Pure-neutral text keeps the LTR default.
        ("120/80", "ltr"),
        ("98%", "ltr"),
        ("...", "ltr"),
        // Ties fall back to first-strong.
        ("AB حس", "ltr"),
        ("حس AB", "rtl"),
    ] {
        assert_eq!(base_direction(text), expected, "{text:?}");
    }
}

#[test]
fn injected_mark_follows_majority_without_embeddings() {
    for (text, expected_mark) in [
        ("MI در ECG مشاهده شد", RLM),
        ("TKA سمت راست انجام شد", RLM),
        ("HbA1c برابر 7.2 درصد است", RLM),
        ("بیمار CT scan normal", LRM),
        ("patient has stable vitals", LRM),
        ("120/80", LRM),
        ("98%", LRM),
    ] {
        let injected = to_injected(text);
        assert!(injected.starts_with(expected_mark), "{text:?}");
        assert_eq!(mark_count(&injected), 1, "{text:?}");
        assert!(
            !injected.contains('\u{202b}') && !injected.contains('\u{202c}'),
            "{text:?}"
        );
        assert_eq!(injected.trim_start_matches([LRM, RLM]), text);
        assert_eq!(to_injected(&injected), injected);
    }
}

// -- display renderer (simplified, port-specific) --------------------------

#[test]
fn display_is_deterministic_and_character_preserving() {
    for text in [
        "فشار خون 120/80 mmHg",
        "MI در ECG مشاهده شد",
        "بیمار CT scan normal",
    ] {
        let a = to_display(text);
        let b = to_display(text);
        assert_eq!(a, b, "{text:?}");
        let mut x: Vec<char> = a.chars().collect();
        let mut y: Vec<char> = text.chars().collect();
        x.sort();
        y.sort();
        assert_eq!(x, y, "{text:?}");
    }
}

#[test]
fn display_never_reverses_numbers_or_latin_runs() {
    for text in ["فشار خون 120/80 mmHg", "MI در ECG مشاهده شد"] {
        let display = to_display(text);
        for atom in ["120/80", "mmHg", "MI", "ECG"] {
            if text.contains(atom) {
                assert!(
                    display.contains(atom),
                    "{text:?} -> {display:?} missing {atom:?}"
                );
            }
        }
    }
}
