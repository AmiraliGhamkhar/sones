//! Phase 5 scientific-format stage: number–unit spacing, closed percent,
//! UCUM unit case and fixed symbols — form only, never a digit — plus the
//! formatting regression corpus over the full pipeline.

use sones::processing::formatter::format_scientific;
use sones::processing::{NormalizeOptions, Pipeline};

fn digits(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// Digits of the numbers in `text`, ignoring digits that belong to a Latin
/// symbol (the `2` of `SpO2`, introduced by a terminology target).
fn number_digits(text: &str) -> String {
    let mut out = String::new();
    let mut prev = ' ';
    let mut in_symbol = false;
    for c in text.chars() {
        if c.is_ascii_digit() {
            in_symbol = prev.is_ascii_alphabetic() || (in_symbol && prev.is_ascii_digit());
            if !in_symbol {
                out.push(c);
            }
        } else {
            in_symbol = false;
        }
        prev = c;
    }
    out
}

#[test]
fn number_unit_spacing() {
    for (input, expected) in [
        ("120/80mmHg", "120/80 mmHg"),
        ("500mg", "500 mg"),
        ("5mL", "5 mL"),
        ("2L", "2 L"),
        ("37°C", "37 °C"),
        ("100mg/kg", "100 mg/kg"),
        ("110mg/dl", "110 mg/dL"),
        ("(500mg)", "(500 mg)"),
        ("500mg.", "500 mg."),
    ] {
        assert_eq!(format_scientific(input), expected, "{input:?}");
    }
}

#[test]
fn percent_is_written_closed() {
    assert_eq!(format_scientific("SpO2 98 %"), "SpO2 98%");
    assert_eq!(format_scientific("98 %."), "98%.");
    assert_eq!(format_scientific("98%"), "98%");
}

#[test]
fn unit_case_follows_ucum() {
    for (input, expected) in [
        ("500 ml", "500 mL"),
        ("500 ML", "500 mL"),
        ("110 mg/dl", "110 mg/dL"),
        ("7.2 mmol/l", "7.2 mmol/L"),
        ("140 meq/l", "140 mEq/L"),
        ("120/80 mmhg", "120/80 mmHg"),
        ("120/80 mm Hg", "120/80 mmHg"),
        ("120/80 mm hg,", "120/80 mmHg,"),
        ("88 BPM", "88 bpm"),
        ("12 g/dl", "12 g/dL"),
        ("5 MG", "5 mg"),
    ] {
        assert_eq!(format_scientific(input), expected, "{input:?}");
    }
}

#[test]
fn fixed_symbols_are_spelled_canonically() {
    assert_eq!(format_scientific("spo2 98%"), "SpO2 98%");
    assert_eq!(format_scientific("SPO2 98%"), "SpO2 98%");
    assert_eq!(format_scientific("hba1c 7.2%"), "HbA1c 7.2%");
    assert_eq!(format_scientific("قند mg/dl"), "قند mg/dL");
}

#[test]
fn simple_units_are_only_recased_after_a_number() {
    // Not after a number: left alone (ambiguous words, not units).
    assert_eq!(format_scientific("per ml"), "per ml");
    assert_eq!(format_scientific("MG is suspected"), "MG is suspected");
    assert_eq!(format_scientific("BPM"), "BPM");
    // Magnesium is never re-cased.
    assert_eq!(format_scientific("2 Mg"), "2 Mg");
    assert_eq!(format_scientific("Mg 2"), "Mg 2");
}

#[test]
fn units_are_never_swapped() {
    // ISMP-error-prone units stay as dictated; only rule targets are linted.
    for text in ["5 cc", "10 IU", "10 U", "5 µg", "5mcg x"] {
        let out = format_scientific(text);
        assert!(
            out.contains(text.split_whitespace().nth(1).unwrap_or("")),
            "{text:?} -> {out:?}"
        );
    }
    assert_eq!(format_scientific("5 cc"), "5 cc");
    assert_eq!(format_scientific("10 IU"), "10 IU");
}

#[test]
fn digits_are_never_changed() {
    for text in [
        "q8h",
        "q12h",
        "HbA1c",
        "SpO2",
        "CO2",
        "T3",
        "BP120/80",
        "دکستروز5 درصد",
        "0.5 mg",
        "5.0 mg",
        ".5 mg",
        "1,000 mL",
        "38.5 °C",
        "10-20 mg",
        "1:1000",
        "D5W 500 ml",
    ] {
        let out = format_scientific(text);
        assert_eq!(digits(&out), digits(text), "{text:?} -> {out:?}");
    }
    // Error-prone numbers are left exactly as dictated (never "fixed").
    assert_eq!(format_scientific("5.0 mg"), "5.0 mg");
    assert_eq!(format_scientific(".5 mg"), ".5 mg");
    assert_eq!(format_scientific("q8h"), "q8h");
    assert_eq!(format_scientific("BP120/80"), "BP120/80");
}

#[test]
fn formatter_is_idempotent() {
    for text in ["120/80mmHg 98 % spo2", "500ml mg/dl", "37°C 88 BPM"] {
        let once = format_scientific(text);
        assert_eq!(format_scientific(&once), once, "{text:?}");
    }
}

#[test]
fn line_breaks_are_kept() {
    assert_eq!(format_scientific("98\n%"), "98\n%");
    assert_eq!(format_scientific("120/80 mm\nHg"), "120/80 mm\nHg");
}

// ---------------------------------------------------- regression corpus

fn pipeline() -> Pipeline {
    Pipeline::new(NormalizeOptions::default(), false).unwrap()
}

/// Formatting regression corpus over the whole pipeline (normalize →
/// cleanup → terminology → format → typography). Each line pins the exact
/// output; digits, doses and negations must survive verbatim.
#[test]
fn formatting_regression_corpus() {
    let p = pipeline();
    for (input, expected) in [
        ("فشار خون 120/80mmHg است", "فشار خون 120/80 mmHg است"),
        ("SpO2 98 % در هوای اتاق", "SpO2 98% در هوای اتاق"),
        ("اشباع اکسیژن 94 درصد", "SpO2 94%"), // form notation after the label (2026-12-22)
        ("قند خون 110 mg/dl", "قند خون 110 mg/dL"),
        ("نرمال سالین 500 ml", "normal saline 500 mL"),
        ("آسپرین 80 میلی‌گرم روزانه", "aspirin 80 میلی‌گرم روزانه"),
        ("متفورمین 500 mg دو بار در روز", "متفورمین 500 mg q12h"),
        ("دیازپام 5 mg", "دیازپام 5 mg"),
        // context_dependent anatomy stays Persian by default.
        ("درد آرنج", "درد آرنج"),
        ("کیست تخمدان", "کیست تخمدان"),
        ("جذب و دفع ثبت شد", "I&O ثبت شد"),
        ("مقیاس برادن 14 است", "Braden scale 14 است"),
        ("مقیاس سقوط مورس 45", "Morse Fall Scale 45"),
        ("هپارین زیرجلدی", "heparin SC"),
        ("بیمار تب ندارد", "بیمار تب ندارد"),
    ] {
        let out = p.process(input).text;
        assert_eq!(out, expected, "{input:?}");
        assert_eq!(number_digits(&out), number_digits(input), "{input:?}");
    }
}

#[test]
fn context_dependent_drug_rules_use_inn_not_abbreviations() {
    let p = Pipeline::new(NormalizeOptions::default(), true).unwrap();
    let out = p.process("دیازپام 5 mg").text;
    assert_eq!(out, "diazepam 5 mg");
    assert!(!out.contains("DZP"));
    let out = p.process("کراتینین 1.4 mg/dl").text;
    assert_eq!(out, "Cr 1.4 mg/dL");
    let out = p.process("حساسیت به پنی‌سیلین").text;
    assert!(out.contains("penicillin"), "{out:?}");
}

#[test]
fn sentence_initial_latin_term_stays_lowercase() {
    // Documented behavior (style guide §1): the pipeline never changes the
    // case of a sentence's first word; a Latin term rewritten from Persian
    // is mid-sentence by definition (Persian has no letter case).
    assert_eq!(pipeline().process("آسپرین قطع شود").text, "aspirin قطع شود");
    // English text keeps whatever case the recognizer produced.
    assert_eq!(
        pipeline().process("Aspirin was stopped").text,
        "Aspirin was stopped"
    );
}
