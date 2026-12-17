//! Integrity of the evaluation script, controls and lexicon (Step 4).

use sones::eval::metrics::{Lexicon, count_phrase};
use sones::eval::record::sheet_html;
use sones::eval::script::{CATEGORIES, ControlKind, Script};
use sones::processing::{NormalizeOptions, Pipeline};

fn script() -> Script {
    Script::embedded().expect("embedded script parses")
}

#[test]
fn script_covers_every_category_and_content_type() {
    let s = script();
    assert!(s.sentences.len() >= 190, "{}", s.sentences.len());
    for cat in CATEGORIES {
        assert!(
            s.sentences.iter().filter(|x| x.category == *cat).count() >= 10,
            "{cat}"
        );
    }
    for tag in [
        "number",
        "decimal",
        "dose",
        "drug",
        "route",
        "frequency",
        "unit",
        "negation",
        "abbrev",
    ] {
        assert!(
            s.sentences.iter().filter(|x| x.has_tag(tag)).count() >= 5,
            "tag {tag} under-represented"
        );
    }
    assert!(
        s.sentences
            .iter()
            .filter(|x| x.category == "general")
            .count()
            >= 25
    );
}

#[test]
fn controls_cover_the_negative_cases() {
    let s = script();
    for kind in [
        ControlKind::Silence,
        ControlKind::RoomNoise,
        ControlKind::CoughKeyboard,
        ControlKind::NonmedicalSpeech,
    ] {
        assert!(s.controls.iter().any(|c| c.kind == kind), "{kind:?}");
    }
    let silence = s
        .controls
        .iter()
        .find(|c| c.kind == ControlKind::Silence)
        .unwrap();
    assert_eq!(silence.duration_s, 60);
}

#[test]
fn annotated_terms_are_lexicon_terms() {
    let s = script();
    let lex = Lexicon::embedded();
    for x in &s.sentences {
        for t in &x.terms {
            assert!(
                lex.contains(t),
                "{}: term {t:?} not in data/eval/medical_terms.txt",
                x.id
            );
        }
    }
}

#[test]
fn annotated_negations_occur_in_the_text() {
    let s = script();
    for x in &s.sentences {
        for cue in &x.negations {
            assert!(
                count_phrase(&x.text, cue) > 0,
                "{}: cue {cue:?} not in text",
                x.id
            );
        }
        if x.has_tag("negation") && x.category == "negation" {
            assert!(
                !x.negations.is_empty(),
                "{}: negation sentence without cue",
                x.id
            );
        }
    }
}

/// Safety invariant: the text pipeline never drops a negation of the
/// perfect transcript, so a lost negation in a report is always a
/// recognition error.
#[test]
fn pipeline_keeps_every_annotated_negation_of_the_reference() {
    let s = script();
    let p = Pipeline::new(NormalizeOptions::default(), false).unwrap();
    for x in &s.sentences {
        let out = p.process(&x.text).text;
        for cue in &x.negations {
            let need = x.negations.iter().filter(|c| *c == cue).count();
            assert!(
                count_phrase(&out, cue) >= need,
                "{}: pipeline lost {cue:?}",
                x.id
            );
        }
    }
}

/// Non-medical speech must not turn into medical terms even when it is
/// transcribed perfectly (otherwise the hallucination check is unfair).
#[test]
fn general_speech_yields_no_medical_terms() {
    let s = script();
    let lex = Lexicon::embedded();
    let p = Pipeline::new(NormalizeOptions::default(), false).unwrap();
    for x in s.sentences.iter().filter(|x| x.category == "general") {
        assert!(x.terms.is_empty(), "{}", x.id);
        assert!(lex.find(&p.process(&x.text).text).is_empty(), "{}", x.id);
    }
    for c in s
        .controls
        .iter()
        .filter(|c| c.kind == ControlKind::NonmedicalSpeech)
    {
        assert!(
            lex.find(&p.process(&c.reference).text).is_empty(),
            "{}",
            c.id
        );
    }
}

#[test]
fn script_holds_no_identifying_fields() {
    // Invented sentences only: no long digit runs (phone / file numbers)
    // and no dates.
    let s = script();
    for x in &s.sentences {
        let digits = sones::eval::metrics::extract_numbers(&x.text);
        assert!(digits.iter().all(|d| d.len() <= 6), "{}", x.id);
        assert!(!x.text.contains('/'), "{}: looks like a date", x.id);
    }
}

#[test]
fn prompt_sheet_lists_every_item() {
    let s = script();
    let html = sheet_html(&s, "S01").unwrap();
    assert!(html.contains("dir=\"rtl\""));
    let items = html.matches("<li").count();
    let split = sones::eval::split::speaker_split("S01").unwrap();
    assert_eq!(items, s.sentences_in(split).count() + s.controls.len());
    assert!(sheet_html(&s, "Ali").is_err());
}
