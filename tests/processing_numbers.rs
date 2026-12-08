//! Numeric clinical-expression protection tests — ported from the reference
//! project (deepgram-fa-speech @ `95c36d6c`, `tests/test_numbers.py`, task
//! section 11) plus the Phase 5 spec extensions (frequency codes, Persian
//! time units, the Persian "روی" blood-pressure connector).

use sones::processing::numbers::{find_numeric_spans, is_inside_numeric_span};

fn span_texts(text: &str) -> Vec<String> {
    find_numeric_spans(text)
        .into_iter()
        .map(|s| text[s.start..s.end].to_string())
        .collect()
}

#[test]
fn protects_expected_span() {
    for (text, expected) in [
        ("فشار خون 120/80 mmHg", "120/80 mmHg"),
        ("SpO2 98%", "98%"),
        ("دمای بدن 37.2 C", "37.2 C"),
        ("HbA1c 7.2%", "7.2%"),
        ("دوز 5 mg", "5 mg"),
        ("500 mg IV تجویز شد", "500 mg"),
        ("توده 2 cm", "2 cm"),
        ("اندازه 10 × 5 mm", "10 × 5 mm"),
    ] {
        let texts = span_texts(text);
        assert!(
            texts
                .iter()
                .any(|t| t.contains(expected) || expected.contains(t.as_str())),
            "{text:?}: {texts:?}"
        );
    }
}

#[test]
fn spans_are_non_overlapping_and_sorted() {
    let text = "BP 120/80 mmHg, HR 88 bpm, T 37.2 C";
    let spans = find_numeric_spans(text);
    for pair in spans.windows(2) {
        assert!(pair[0].end <= pair[1].start);
    }
    let sorted: Vec<usize> = spans.iter().map(|s| s.start).collect();
    assert_eq!(sorted, {
        let mut s = sorted.clone();
        s.sort();
        s
    });
}

#[test]
fn dose_expression_with_route() {
    assert_eq!(span_texts("500 mg IV"), ["500 mg IV"]);
}

#[test]
fn range_expression_protected() {
    let texts = span_texts("دوز 5-10 mg");
    assert!(texts.iter().any(|t| t.contains("5-10")), "{texts:?}");
}

#[test]
fn bare_decimal_protected() {
    assert_eq!(span_texts("مقدار 7.2 است"), ["7.2"]);
}

#[test]
fn no_numbers_returns_empty() {
    assert!(find_numeric_spans("بدون هیچ عددی").is_empty());
}

#[test]
fn date_like_pattern_protected() {
    let texts = span_texts("تاریخ 1403/06/12");
    assert!(texts.iter().any(|t| t.contains("1403")), "{texts:?}");
}

#[test]
fn time_like_pattern_protected() {
    assert_eq!(span_texts("ساعت 14:30 مراجعه کرد"), ["14:30"]);
}

#[test]
fn a_date_is_protected_as_one_contiguous_span() {
    for text in [
        "2024-01-05",
        "1403/06/12",
        "5/1/2024",
        "تاریخ 2024-01-05 مراجعه کرد",
        "تاریخ 1403/06/12 مراجعه کرد",
    ] {
        // Character indices of the digits/separators, byte offsets in Rust.
        let marks: Vec<usize> = text
            .char_indices()
            .filter(|(_, ch)| ch.is_numeric() || matches!(ch, '-' | '/' | ':'))
            .map(|(i, _)| i)
            .collect();
        if marks.is_empty() {
            continue;
        }
        let (first, last) = (marks[0], *marks.last().unwrap());
        let spans = find_numeric_spans(text);
        let covering: Vec<_> = spans
            .iter()
            .filter(|s| s.start <= first && s.end > last)
            .collect();
        assert_eq!(
            covering.len(),
            1,
            "{text:?}: date split across spans: {spans:?}"
        );
        for mark in marks {
            assert!(
                covering[0].start <= mark && mark < covering[0].end,
                "{text:?}: separator byte {mark} unprotected"
            );
        }
    }
}

#[test]
fn moving_dates_first_did_not_steal_ratios_ranges_or_times() {
    for (text, expected) in [
        ("120/80 mmHg", "120/80 mmHg"),
        ("5-10 mg", "5-10 mg"),
        ("10x5", "10x5"),
        ("14:30", "14:30"),
        ("2 to 4 cm", "2 to 4 cm"),
    ] {
        assert!(span_texts(text).contains(&expected.to_string()), "{text:?}");
    }
}

#[test]
fn letter_glued_digit_starts_a_protected_span() {
    for (text, expected) in [
        ("فشارخون120/80mmHg", "120/80mmHg"),
        ("دکستروز5 درصد", "5 درصد"),
        ("BP120/80", "120/80"),
        ("دوز5گرم", "5گرم"),
        ("CO2", "2"),
    ] {
        assert!(span_texts(text).contains(&expected.to_string()), "{text:?}");
    }
}

#[test]
fn persian_clinical_units_are_part_of_numeric_span() {
    for (text, unit) in [
        ("5 گرم", "گرم"),
        ("500 میلی\u{200c}گرم", "میلی\u{200c}گرم"),
        ("10 میلی لیتر", "میلی لیتر"),
        ("70 کیلوگرم", "کیلوگرم"),
        ("3 سانتی\u{200c}متر", "سانتی\u{200c}متر"),
        ("5 میلی مول", "میلی مول"),
        ("38 درجه", "درجه"),
    ] {
        let texts = span_texts(text);
        assert!(
            texts.iter().any(|t| t.contains(unit)),
            "{text:?}: {texts:?}"
        );
    }
}

#[test]
fn range_span_does_not_end_with_a_detached_space() {
    for text in ["3-4 روز", "3-4 بار", "5-10 میلی\u{200c}گرم"] {
        let spans = find_numeric_spans(text);
        assert!(!spans.is_empty(), "{text:?}");
        for s in &spans {
            assert!(!text[s.start..s.end].ends_with(' '), "{text:?}");
        }
    }
}

// -- Phase 5 spec extensions ----------------------------------------------

#[test]
fn frequency_codes_are_protected() {
    for text in [
        "q8h", "q12h", "BID", "tid", "QID", "QOD", "QD", "PRN", "STAT",
    ] {
        let texts = span_texts(text);
        assert_eq!(texts, vec![text.to_string()], "{text:?}");
    }
    // Whole-token only: a glued word is not a frequency token (the digit
    // still gets bare-number protection, matching the CO2-style guards).
    assert!(span_texts("BIDO").is_empty());
    assert_eq!(span_texts("xq8h"), ["8"]);
}

#[test]
fn persian_time_units_protect_frequency_durations() {
    for (text, expected) in [
        ("هر 8 ساعت", "8 ساعت"),
        ("هر 12 ساعت", "12 ساعت"),
        ("3 هفته", "3 هفته"),
        ("2 ماه", "2 ماه"),
        ("30 دقیقه", "30 دقیقه"),
    ] {
        assert!(span_texts(text).contains(&expected.to_string()), "{text:?}");
    }
}

#[test]
fn persian_blood_pressure_ratio_is_one_span() {
    // The task example: dictated as "۱۴۰ روی ۹۰".
    let texts = span_texts("فشار خون 140 روی 90 است");
    assert!(texts.contains(&"140 روی 90".to_string()), "{texts:?}");
}

#[test]
fn spo2_percent_is_protected() {
    let texts = span_texts("SpO2 98%");
    assert!(texts.contains(&"98%".to_string()), "{texts:?}");
}

#[test]
fn is_inside_numeric_span_semantics() {
    let spans = find_numeric_spans("500 mg IV done");
    let in_span = &spans[0];
    assert!(is_inside_numeric_span(&spans, in_span.start, in_span.end));
    assert!(is_inside_numeric_span(
        &spans,
        in_span.start + 1,
        in_span.end
    ));
    assert!(!is_inside_numeric_span(
        &spans,
        in_span.start,
        in_span.end + 1
    ));
}
