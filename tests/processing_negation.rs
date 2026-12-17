//! Negation / clinical-fidelity guard tests — ported from the reference
//! project (deepgram-fa-speech @ `95c36d6c`, `tests/test_negation.py`, task
//! section 10).

use sones::processing::NormalizeOptions;
use sones::processing::negation::{contains_negation, find_negation_spans};
use sones::processing::normalize::normalize;
use sones::processing::terminology::TerminologyEngine;

fn span_texts(text: &str) -> Vec<String> {
    find_negation_spans(text)
        .into_iter()
        .map(|(s, e)| text[s..e].to_string())
        .collect()
}

fn full_engine() -> TerminologyEngine {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), true);
    let raw = sones::processing::terminology::builtin_rule_tables().unwrap();
    engine.load(&raw).unwrap();
    engine
}

#[test]
fn detects_nadarad() {
    assert!(contains_negation("تب ندارد"));
}

#[test]
fn detects_vojood_nadarad() {
    assert!(contains_negation("شواهدی از خونریزی وجود ندارد"));
}

#[test]
fn detects_moshahede_nashod() {
    assert!(contains_negation("توده\u{200c}ای مشاهده نشد"));
}

#[test]
fn detects_bedoon() {
    assert!(contains_negation("بدون علامت"));
}

#[test]
fn detects_manfi_ast() {
    assert!(contains_negation("تست منفی است"));
}

#[test]
fn detects_rad_mishavad() {
    assert!(contains_negation("MI رد می\u{200c}شود"));
}

#[test]
fn medical_negation_regressions() {
    for text in [
        "توده مشاهده نشد",
        "درد ندارد",
        "شواهدی از DVT وجود ندارد",
        "بیماری قلبی ندارد",
        "MI مشاهده نشد",
    ] {
        assert!(contains_negation(text), "{text:?}");
    }
}

#[test]
fn no_negation_in_positive_statement() {
    assert!(!contains_negation("بیمار سکته قلبی دارد"));
}

#[test]
fn spans_are_non_overlapping() {
    let text = "ندارد و منفی است";
    let spans = find_negation_spans(text);
    for pair in spans.windows(2) {
        assert!(pair[0].1 <= pair[1].0);
    }
}

#[test]
fn longest_marker_preferred_over_substring() {
    let spans = find_negation_spans("وجود ندارد");
    assert_eq!(spans.len(), 1);
    assert_eq!(&"وجود ندارد"[spans[0].0..spans[0].1], "وجود ندارد");
}

#[test]
fn past_tense_and_denial_markers_are_recognized() {
    for text in [
        "بیمار شکایتی نداشت",
        "تب نداشت",
        "سابقه بیماری قلبی نداشتند",
        "آزمون منفی نبود",
        "هیچ توده\u{200c}ای دیده نشد",
        "آنژیوگرافی انجام نشد",
        "رویت نشد",
        "وجود نداشت",
        "رد گردید",
        "فاقد سابقه دیابت",
        "نمی\u{200c}شود تجویز کرد",
        "درد قفسه سینه را نفی کرد",
        "سابقه سکته نفی شد",
        "نفی سابقه بیماری کلیوی",
    ] {
        assert!(contains_negation(text), "{text:?}");
        assert!(!find_negation_spans(text).is_empty(), "{text:?}");
    }
}

#[test]
fn positive_statements_and_measurements_are_not_flagged() {
    for text in [
        "بیمار سکته قلبی دارد",
        "دوز 5 mg تجویز شد",
        "اشباع اکسیژن 94 درصد است",
        "درصد بهبود بالا بود",
        "تاریخ مرداد 1403",
        "بیمار مرخص شد",
        "دستگاه تنفس وصل است",
    ] {
        assert!(!contains_negation(text), "{text:?} was flagged as negated");
    }
}

#[test]
fn past_tense_negation_is_protected_from_terminology_rewriting() {
    // The point of the marker list: the negated finding survives intact,
    // even with context-dependent rules enabled.
    let engine = full_engine();
    for text in [
        "هیچ توده\u{200c}ای دیده نشد",
        "آنژیوگرافی انجام نشد",
        "تب نداشت",
    ] {
        let result = engine.apply(&normalize(text), &[]);
        assert!(
            contains_negation(&result),
            "{text:?} lost its negation: {result:?}"
        );
    }
}

#[test]
fn longest_marker_still_wins_after_the_list_grew() {
    let spans = find_negation_spans("وجود نداشت");
    assert_eq!(spans.len(), 1);
    assert_eq!(&"وجود نداشت"[spans[0].0..spans[0].1], "وجود نداشت");
}

#[test]
fn spaced_mi_verb_markers_are_recognized() {
    for text in ["تجویز نمی شود", "MI رد می شود", "قابل انجام نمی شود"]
    {
        assert!(contains_negation(text), "{text:?}");
        assert!(!find_negation_spans(text).is_empty(), "{text:?}");
    }
}

#[test]
fn spaced_marker_is_one_span() {
    let text = "تجویز نمی شود";
    let spans = find_negation_spans(text);
    assert_eq!(spans.len(), 1);
    assert_eq!(&text[spans[0].0..spans[0].1], "نمی شود");
}

#[test]
fn mixed_spellings_produce_non_overlapping_spans() {
    let text = "نمی\u{200c}شود و نمی شود";
    let spans = find_negation_spans(text);
    assert_eq!(spans.len(), 2);
    for pair in spans.windows(2) {
        assert!(pair[0].1 <= pair[1].0);
    }
    assert_eq!(span_texts(text), ["نمی\u{200c}شود", "نمی شود"]);
}

#[test]
fn negation_inside_a_persian_word_is_not_a_collision() {
    // `منفی` contains `نفی`; the longest marker wins, so the span is `منفی`.
    let spans = find_negation_spans("منفی");
    assert_eq!(spans.len(), 1);
    assert_eq!(&"منفی"[spans[0].0..spans[0].1], "منفی");
}

// -- Step 1: whole-word negation cues (English + Persian verb forms) --------

use sones::processing::negation::{count_negation_cues, is_english_cue, is_persian_cue};

#[test]
fn english_negation_cues_are_recognized_and_protected() {
    for text in [
        "no chest pain",
        "patient denies dyspnea",
        "denied fever",
        "troponin negative",
        "without edema",
        "pulses absent",
        "abdomen non-tender",
        "does not smoke",
        "doesn't smoke",
        "No fever",
        "NOT reactive",
    ] {
        assert!(contains_negation(text), "{text:?}");
        assert_eq!(count_negation_cues(text), 1, "{text:?}");
    }
    // A protected English cue is never rewritten by a terminology rule.
    let engine = full_engine();
    let out = engine.apply("no سکته قلبی", &[]);
    assert!(out.starts_with("no "), "{out:?}");
}

#[test]
fn english_cues_do_not_collide_with_ordinary_words() {
    for text in [
        "normal sinus rhythm",
        "note the nodule",
        "nonetheless stable", // "nonetheless" is not "non-"
        "knot",
        "denotes",
        "notable",
        "absentee",
    ] {
        assert_eq!(count_negation_cues(text), 0, "{text:?}");
    }
    assert!(is_english_cue("non-reactive"));
    assert!(!is_english_cue("non"));
    assert!(is_english_cue("isn't"));
}

#[test]
fn persian_negated_verbs_and_words_are_cues() {
    for word in [
        "ندارد",
        "نداشت",
        "نیست",
        "نبود",
        "نشد",
        "نشده",
        "نکرد",
        "نکرده\u{200c}اند",
        "ندید",
        "نمی\u{200c}شود",
        "نمیشود",
        "نمی",
        "نخورد",
        "نگرفت",
        "نیامد",
        "نباید",
        "نه",
        "عدم",
        "منفی",
        "بدون",
        "فاقد",
        "هیچ",
        "انکار",
    ] {
        assert!(is_persian_cue(word), "{word:?}");
    }
}

#[test]
fn persian_words_starting_with_noon_are_not_cues() {
    for word in [
        "نبض",
        "نرمال",
        "نارسایی",
        "نوار",
        "نمونه",
        "نشانه",
        "نشان",
        "نتیجه",
        "نوزاد",
        "نفس",
        "نیاز",
        "نسبت",
        "ندول",
        "نخاع",
        "نکروز",
        "نزد",
        "نمود",
        "نیز",
        "نگران",
        "نرم",
    ] {
        assert!(!is_persian_cue(word), "{word:?}");
    }
    assert_eq!(count_negation_cues("نبض رادیال نرمال و نمونه ارسال شد"), 0);
}

#[test]
fn rad_plus_verb_counts_once() {
    assert_eq!(count_negation_cues("MI رد شد"), 1);
    assert_eq!(count_negation_cues("MI رد می\u{200c}شود"), 1);
    assert_eq!(count_negation_cues("MI رد می شود"), 1);
    assert_eq!(count_negation_cues("درصد بهبود"), 0);
}
