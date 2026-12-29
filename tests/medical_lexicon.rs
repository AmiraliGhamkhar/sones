//! Medical lexicon (v0.3.0): data validation and text-level normalization
//! checks built from the owner's dictionary and nursing templates.
//!
//! * `data/medical_lexicon.toml` validates, covers every dictionary concept
//!   and only biases safe phrases;
//! * every rewrite form and written variant types the entry's output, in
//!   both term styles, without touching numbers or negations;
//! * the owner's nursing templates (`data/lexicon/nursing_templates_fa.txt`)
//!   pass through the pipeline with their English terms in style-guide form,
//!   and the same sentences *as a nurse says them* type those terms.

use std::collections::BTreeSet;

use sones::processing::fidelity::signature;
use sones::processing::lexicon::{Lexicon, builtin_rule_tables, has_number};
use sones::processing::negation::count_negation_cues;
use sones::processing::{NormalizeOptions, Pipeline, TermStyle};

fn replace() -> Pipeline {
    Pipeline::new(NormalizeOptions::default(), false).unwrap()
}

fn bilingual() -> Pipeline {
    Pipeline::new(NormalizeOptions::default(), false)
        .unwrap()
        .with_term_style(TermStyle::Bilingual)
}

#[test]
fn the_lexicon_validates_and_covers_every_dictionary_concept() {
    let lex = Lexicon::builtin().unwrap();
    assert!(lex.version.starts_with("0.3.5"), "{}", lex.version);
    let csv = include_str!("../data/lexicon/medical_dictionary.csv");
    let ids: BTreeSet<&str> = csv
        .lines()
        .skip(1)
        .filter_map(|l| l.trim_start_matches('\u{feff}').split(',').next())
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(ids.len(), 282, "dictionary concepts");
    let covered: BTreeSet<&str> = lex
        .entry
        .iter()
        .flat_map(|e| e.sources.iter().map(String::as_str))
        .collect();
    let missing: Vec<&&str> = ids.iter().filter(|id| !covered.contains(**id)).collect();
    assert!(missing.is_empty(), "concepts without an entry: {missing:?}");
    // template vocabulary is in too
    assert!(
        lex.entry
            .iter()
            .any(|e| e.id == "tpl_iv_line" && e.output == "IV-Line")
    );
}

#[test]
fn bias_phrases_never_carry_numbers_or_negations() {
    let lex = Lexicon::builtin().unwrap();
    let phrases = lex.bias_phrases();
    assert!(
        phrases.len() > 100 && phrases.len() <= 500,
        "{}",
        phrases.len()
    );
    for p in &phrases {
        assert!(!has_number(p), "{p}");
        assert_eq!(count_negation_cues(p), 0, "{p}");
        assert!(p.chars().filter(|c| !c.is_whitespace()).count() >= 3, "{p}");
    }
    // ISMP: no banned form is ever an output
    for e in &lex.entry {
        for banned in [
            "QD", "qd", "QOD", "U", "IU", "cc", "µg", "HS", "D/C", "DC", "SQ", "OD",
        ] {
            assert!(
                !e.output.split_whitespace().any(|w| w == banned),
                "{}: output {}",
                e.id,
                e.output
            );
        }
    }
}

#[test]
fn every_rewrite_form_and_variant_types_the_output() {
    let lex = Lexicon::builtin().unwrap();
    let derived: BTreeSet<String> = builtin_rule_tables()
        .unwrap()
        .iter()
        .filter_map(|t| t.get("from").and_then(|v| v.as_str()))
        .map(|s| s.to_string())
        .collect();
    let (rep, bil) = (replace(), bilingual());
    let mut checked = 0;
    for e in &lex.entry {
        for form in e.rewrite.iter().chain(&e.variants) {
            if !derived.contains(form) {
                continue; // an existing rule table decides this form
            }
            let latin = form.chars().any(|c| c.is_ascii_alphabetic());
            let input = if latin {
                format!("aspirin 81 mg {form} today")
            } else {
                format!("بیمار {form} دارد")
            };
            for (style, p) in [("replace", &rep), ("bilingual", &bil)] {
                let out = p.process(&input).text;
                assert!(
                    out.contains(&e.output),
                    "{} ({style}): {input:?} -> {out:?}, expected {:?}",
                    e.id,
                    e.output
                );
            }
            checked += 1;
        }
    }
    assert!(checked > 150, "{checked}");
}

#[test]
fn rewrites_never_touch_numbers_or_negations() {
    let lex = Lexicon::builtin().unwrap();
    let p = bilingual();
    for e in &lex.entry {
        for form in &e.rewrite {
            for input in [
                format!("{form} 120 روی 80 ندارد"),
                format!("{form} 0.5 میلی‌گرم هر 8 ساعت"),
                format!("{form} نیست و {form} منفی است"),
            ] {
                let normalized = sones::processing::normalize::normalize(&input);
                let out = p.process(&input).text;
                let (a, b) = (signature(&normalized), signature(&out));
                assert_eq!(a.numbers, b.numbers, "{}: {input:?} -> {out:?}", e.id);
                assert_eq!(a.negations, b.negations, "{}: {input:?} -> {out:?}", e.id);
            }
        }
    }
}

/// The owner's templates, line by line (header comments skipped).
fn template_lines() -> Vec<&'static str> {
    include_str!("../data/lexicon/nursing_templates_fa.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .collect()
}

#[test]
fn nursing_templates_keep_their_terms_numbers_and_negations() {
    let lines = template_lines();
    assert!(lines.len() >= 5, "{}", lines.len());
    let all = lines.join("\n");
    for p in [replace(), bilingual()] {
        let out = p.process(&all).text;
        for term in [
            "PR:",
            "SpO2:",
            "BP:",
            "IV-Line",
            "CBC",
            "PT",
            "PTT",
            "BG",
            "Morse",
            "Braden",
            "ISBAR",
            "OOB",
            "PO",
            "SMART",
            "Bed Side Up",
        ] {
            assert!(out.contains(term), "{term} missing in template output");
        }
        assert!(!out.contains("SPo2"), "SPo2 must be written SpO2");
        let normalized = sones::processing::normalize::normalize(&all);
        assert_eq!(
            count_negation_cues(&normalized),
            count_negation_cues(&out),
            "negations changed"
        );
        assert_eq!(
            signature(&normalized).numbers,
            signature(&out).numbers,
            "numbers changed"
        );
        // Persian template words stay Persian
        for word in [
            "مددجو",
            "فلبیت",
            "دیورز",
            "دیفیکیشن",
            "نرس کال",
            "آنژیوکت",
            "اکیموز",
        ] {
            assert!(out.contains(word), "{word} changed");
        }
    }
}

#[test]
fn template_sentences_as_a_nurse_says_them_type_the_template_terms() {
    // (dictated, expected in replace style, expected in bilingual style)
    let cases = [
        (
            "علائم حیاتی شامل پی آر 88 و اس پی او تو 96 و بی پی 120 روی 80 می باشد",
            "V/S شامل PR 88 و SpO2 96 و BP 120/80 می باشد",
            "علائم حیاتی (V/S) شامل PR 88 و SpO2 96 و BP 120/80 می باشد",
        ),
        (
            "آزمایشات سی بی سی لخته بی جی پی تی پی تی تی ارسال شد",
            "آزمایشات CBC لخته BG PT PTT ارسال شد",
            "آزمایشات CBC لخته BG PT PTT ارسال شد",
        ),
        (
            "آی وی لاین سایز 20 از دست چپ فیکس شد و فلبیت و قرمزی ندارد",
            "IV-Line سایز 20 از دست چپ فیکس شد و فلبیت و قرمزی ندارد",
            "IV-Line سایز 20 از دست چپ فیکس شد و فلبیت و قرمزی ندارد",
        ),
        (
            "بیمار او او بی با کمک می باشد و پی او با رژیم غذایی معمولی",
            "بیمار OOB با کمک می باشد و PO با رژیم غذایی معمولی",
            "بیمار OOB با کمک می باشد و PO با رژیم غذایی معمولی",
        ),
        (
            "رعایت بد ساید آپ دو طرفه در هنگام استراحت",
            "رعایت Bed Side Up دو طرفه در هنگام استراحت",
            "رعایت بد ساید آپ (Bed Side Up) دو طرفه در هنگام استراحت",
        ),
        (
            "از همکار به روش آیزبار تحویل گرفته شد",
            "از همکار به روش ISBAR تحویل گرفته شد",
            "از همکار به روش آیزبار (ISBAR) تحویل گرفته شد",
        ),
        (
            "آموزشات بر اساس پروتکل اسمارت ارایه شد",
            "آموزشات بر اساس پروتکل SMART ارایه شد",
            "آموزشات بر اساس پروتکل SMART ارایه شد",
        ),
    ];
    let (rep, bil) = (replace(), bilingual());
    for (dictated, want_rep, want_bil) in cases {
        assert_eq!(rep.process(dictated).text, want_rep, "replace: {dictated}");
        assert_eq!(
            bil.process(dictated).text,
            want_bil,
            "bilingual: {dictated}"
        );
    }
}

#[test]
fn written_frequency_variants_normalize_to_the_style_guide_form() {
    let p = replace();
    for (input, want) in [
        ("metformin 500 mg QD", "metformin 500 mg daily"),
        ("aspirin 81 mg q.d.", "aspirin 81 mg daily"),
        (
            "heparin 5000 units qod",
            "heparin 5000 units every other day",
        ),
        ("paracetamol 1 g q.i.d.", "paracetamol 1 g QID"),
        ("amoxicillin 500 mg tid", "amoxicillin 500 mg TID"),
        ("morphine 2 mg IV prn", "morphine 2 mg IV PRN"),
        ("enoxaparin 40 mg SQ", "enoxaparin 40 mg SC"),
        ("SPo2 94", "SpO2 94"),
    ] {
        assert_eq!(p.process(input).text, want, "{input}");
    }
    // ambiguous ISMP forms are left as dictated (never guessed)
    for input in ["insulin 10 U", "1 tab OD", "D/C heparin", "10 cc"] {
        assert_eq!(p.process(input).text, input, "{input}");
    }
}

/// v0.3.1 verification fixes and owner decisions (2026-12-21).
#[test]
fn v031_owner_decisions_and_verification_fixes() {
    let p = replace();
    for (input, expected) in [
        // A1: «پی او تو» is PO2 (blood gas), never SpO2 and never «PO تو»
        ("گازهای خون شریانی پی او تو 60", "ABG پی او تو 60"),
        ("اس پی او تو 96", "SpO2 96"),
        // A3: lowercase qd is normalized like QD
        ("دارو qd داده شود", "دارو daily داده شود"),
        ("دارو QD داده شود", "دارو daily داده شود"),
        // A4: bare route words only next to a drug, dose or injection
        ("آمفیزم زیر پوستی دارد", "آمفیزم زیر پوستی دارد"),
        ("خونریزی زیر پوستی ندارد", "خونریزی زیر پوستی ندارد"),
        ("آمفیزم زیرجلدی دارد", "آمفیزم زیرجلدی دارد"),
        ("هپارین 5000 واحد زیر پوستی", "heparin 5000 واحد SC"),
        (
            "انسولین 10 واحد زیرجلدی تزریق شد",
            "insulin 10 واحد SC تزریق شد",
        ),
        // B: frequencies
        ("متفورمین 500 mg دو بار در روز", "متفورمین 500 mg q12h"),
        ("دوبار در روز", "q12h"),
        ("دو نوبت در روز", "q12h"),
        ("بی آی دی", "BID"),
        ("داروی b.i.d.", "داروی BID"),
        ("روزی یکبار", "daily"),
        ("روزی یک بار", "daily"),
        // B: «سی سی» is mL only as a unit right after a number
        ("شربت 5 سی سی", "شربت 5 mL"),
        // v0.3.5: a number word before a unit is written as digits
        ("پنج سی سی شربت", "5 mL شربت"),
        ("سی سی یو", "CCU"),
        // B: kept Persian / as dictated
        ("بیمار ناشتا است", "بیمار ناشتا است"),
        ("پس از عمل", "پس از عمل"),
    ] {
        let out = p.process(input).text;
        assert_eq!(out, expected, "{input}");
        let (a, b) = (signature(&p.process(input).normalized), signature(&out));
        assert_eq!(a.numbers, b.numbers, "{input}: numbers/units");
        assert_eq!(a.negations, b.negations, "{input}: negations");
    }
    // PT, PE, RR, Ca, SR are left as dictated
    for abbr in ["PT", "PE", "RR", "Ca", "SR"] {
        assert_eq!(p.process(abbr).text, abbr);
    }
}

#[test]
fn unit_words_are_never_bias_phrases() {
    let lex = Lexicon::builtin().unwrap();
    for phrase in lex.bias_phrases() {
        assert!(
            !sones::processing::lexicon::contains_unit_word(&phrase),
            "{phrase}"
        );
    }
    let phrases = lex.bias_phrases();
    for unit in ["میلی اکی والان", "میلی گرم", "واحد", "سی سی", "شیاف", "ویال"]
    {
        assert!(!phrases.iter().any(|p| p == unit), "{unit}");
    }
    // placement: only decoder-placed forms are biased
    let placement = include_str!("../data/lexicon/placement.csv");
    for line in placement.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() >= 5 && !cols[4].starts_with("دیکودر") {
            let key = sones::processing::lexicon::key(cols[1]);
            assert!(
                !phrases.contains(&key),
                "{key} is placed outside the decoder"
            );
        }
    }
}

#[test]
fn the_owner_dictionary_is_committed_and_names_the_same_concepts() {
    let csv = include_str!("../data/lexicon/persian_english_medical_dictionary.csv");
    let header = csv.lines().next().unwrap().trim_start_matches('\u{feff}');
    assert_eq!(
        header,
        "شماره,فارسی,English,دسته,نوع,اختصارها و معادل‌های دیگر"
    );
    assert_eq!(csv.lines().count(), 576);
    let old = include_str!("../data/lexicon/medical_dictionary.csv");
    let old_en: BTreeSet<&str> = old
        .lines()
        .skip(1)
        .filter_map(|l| l.split(',').nth(2))
        .collect();
    for line in csv.lines().skip(1) {
        let en = line.split(',').nth(2).unwrap();
        assert!(old_en.contains(en), "{en}");
    }
}

/// v0.3.5 vocabulary: common ward drugs. The owner's reports write drug
/// names in Persian, so another spelling of a drug is written as the usual
/// Persian one, in both term styles, and the dose is never touched.
#[test]
fn v035_ward_drugs_and_their_spellings() {
    for p in [replace(), bilingual()] {
        for (input, expected) in [
            ("مرفین 2 میلی‌گرم تزریق شد", "مورفین 2 میلی‌گرم تزریق شد"),
            ("مورفین 2 میلی‌گرم تزریق شد", "مورفین 2 میلی‌گرم تزریق شد"),
            ("فورزماید 40 میلی‌گرم", "فوروزماید 40 میلی‌گرم"),
            ("فوروسماید 40 میلی‌گرم", "فوروزماید 40 میلی‌گرم"),
            ("وانکومایسین 1 g", "ونکومایسین 1 g"),
            ("پانتوپرازول 40 میلی‌گرم", "پنتوپرازول 40 میلی‌گرم"),
            ("دکسامتازون 8 میلی‌گرم", "دگزامتازون 8 میلی‌گرم"),
            ("نور اپی نفرین شروع شد", "نوراپی نفرین شروع شد"),
            ("سفتریاکسن 1 g هر 12 ساعت", "سفتریاکسون 1 g هر 12 ساعت"),
            ("آلرژی به مرفین ندارد", "آلرژی به مورفین ندارد"),
            (
                "داروی anticoagulant انوکسپارین 40 میلی‌گرم",
                "داروی anticoagulant انوکساپارین 40 میلی‌گرم",
            ),
        ] {
            let out = p.process(input).text;
            assert_eq!(out, expected, "{input}");
            let (a, b) = (signature(&p.process(input).normalized), signature(&out));
            assert_eq!(a.numbers, b.numbers, "{input}: numbers/units");
            assert_eq!(a.negations, b.negations, "{input}: negations");
        }
    }
    let lex = Lexicon::builtin().unwrap();
    let vocab: Vec<_> = lex
        .entry
        .iter()
        .filter(|e| e.sources.iter().any(|s| s == "vocab_0.3.5"))
        .collect();
    assert!(vocab.len() >= 40, "{}", vocab.len());
    for e in vocab {
        assert!(!e.has_number, "{}", e.id);
        assert!(
            e.bias
                .iter()
                .all(|b| Some(b) == e.fa.as_ref() || b == &e.output),
            "{}: only the usual spelling is biased",
            e.id
        );
        assert!(!e.rewrite.contains(&e.output), "{}", e.id);
    }
}

/// v0.3.5 vocabulary: clinical, medical and nursing terms. Another spelling
/// or pronunciation types the usual spelling (or the existing rule's target),
/// in both term styles, and numbers and negations survive.
#[test]
fn v035_clinical_terms_and_their_spellings() {
    for p in [replace(), bilingual()] {
        for (input, expected) in [
            ("بیمار دیسپنی دارد", "بیمار دیس پنه دارد"),
            ("هایپوکسی ندارد", "هیپوکسی ندارد"),
            ("هایپوگلیسمی با قند 55", "هیپوگلیسمی با قند 55"),
            ("هماچوری مشاهده نشد", "هماتوری مشاهده نشد"),
            ("اولیگوری دارد", "الیگوری دارد"),
            ("هایپوتنشن 85/50", "هیپوتانسیون 85/50"),
            ("ونتیلاتر وصل است", "ونتیلاتور وصل است"),
            ("انتوباسیون انجام شد", "اینتوباسیون انجام شد"),
            ("تراکیاستومی تمیز است", "تراکئوستومی تمیز است"),
            ("ترانسفیوژن 1 واحد خون", "ترانسفوزیون 1 واحد خون"),
            ("چست تیوپ سمت راست", "چست تیوب سمت راست"),
            ("کولوستومی فعال است", "کلستومی فعال است"),
            ("ویزنگ و کرکل ندارد", "ویزینگ و کراکل ندارد"),
            ("نبولایز شد", "نبولایز شد"),
            ("سنترال تلفن", "سنترال تلفن"),
        ] {
            let out = p.process(input).text;
            assert_eq!(out, expected, "{input}");
            let (a, b) = (signature(&p.process(input).normalized), signature(&out));
            assert_eq!(a.numbers, b.numbers, "{input}: numbers/units");
            assert_eq!(a.negations, b.negations, "{input}: negations");
        }
    }
}
