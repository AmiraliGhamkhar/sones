//! Representative coverage of the 17 terminology domains named in the
//! product specification, exercised against the shipped rule table
//! (`data/corrections.toml`, ported verbatim from deepgram-fa-speech @
//! `95c36d6c`).
//!
//! The reference data carries no domain/specialty tags (they are empty in
//! `corrections.yaml`), so this file pins each domain through representative
//! shipped rules — never invented ones. Where a domain's representative rule
//! is `context_dependent`, both behaviors are pinned: the default engine
//! preserves the dictated phrase (uncertain text preserved rather than
//! guessed) and the opt-in engine applies it. One domain (pediatrics) has no
//! dedicated shipped rules; its test pins safe passthrough instead.

use sones::processing::NormalizeOptions;
use sones::processing::normalize::normalize;
use sones::processing::terminology::{TerminologyEngine, builtin_rule_tables};

fn make_engine(context: bool) -> TerminologyEngine {
    let mut engine = TerminologyEngine::new(NormalizeOptions::default(), context);
    engine.load(&builtin_rule_tables().unwrap()).unwrap();
    engine
}

fn apply(engine: &TerminologyEngine, text: &str) -> String {
    engine.apply(&normalize(text), &[])
}

#[test]
fn domain_general_medicine() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "بیماری مزمن انسدادی ریوی"), "COPD");
    assert_eq!(apply(&engine, "علائم حیاتی بررسی شد"), "V/S بررسی شد");
}

#[test]
fn domain_nursing_fundamentals() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "مراقبتهای ویژه انجام شد"), "ICU انجام شد");
    assert_eq!(apply(&engine, "واحد مراقبت قلبی"), "CCU");
}

#[test]
fn domain_vital_signs_and_patient_assessment() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "اشباع اکسیژن 98 درصد"), "SpO2 98 درصد");
    assert_eq!(apply(&engine, "تعداد تنفس 18"), "RR 18");
}

#[test]
fn domain_medication_administration() {
    let engine = make_engine(false);
    assert_eq!(
        apply(&engine, "تزریق داخل مفصلی انجام شد"),
        "Intra-articular injection انجام شد"
    );
}

#[test]
fn domain_pharmacology() {
    // The short dosage-form words are context_dependent on purpose: a bare
    // "قرص" is too ambiguous to rewrite by default.
    let default_engine = make_engine(false);
    assert_eq!(apply(&default_engine, "قرص داده شد"), "قرص داده شد");
    let opt_in = make_engine(true);
    assert_eq!(apply(&opt_in, "قرص داده شد"), "Tab داده شد");
}

#[test]
fn domain_iv_therapy() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "ترومبوز وریدی عمقی"), "DVT");
    assert_eq!(apply(&engine, "ورید اجوف تحتانی"), "IVC");
}

#[test]
fn domain_wound_care() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "پانسمان شد"), "Dressing شد");
    assert_eq!(apply(&engine, "بخیه زده شد"), "Suturing زده شد");
}

#[test]
fn domain_icu_and_emergency_nursing() {
    let engine = make_engine(false);
    assert_eq!(
        apply(&engine, "بیمار در آی سی یو بستری شد"),
        "بیمار در ICU بستری شد"
    );
    assert_eq!(apply(&engine, "سی پی آر انجام شد"), "CPR انجام شد");
}

#[test]
fn domain_infection_prevention() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "عفونت زخم"), "Infection زخم");
    assert_eq!(apply(&engine, "پانسمان استریل"), "Sterile dressing");
}

#[test]
fn domain_laboratory_and_specimen_collection() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "تجزیه ادرار درخواست شد"), "U/A درخواست شد");
    // Ambiguous one-word terms stay put by default...
    assert_eq!(apply(&engine, "نمونه گرفته شد"), "نمونه گرفته شد");
    // ...and are rewritten only under the reviewed opt-in configuration.
    let opt_in = make_engine(true);
    assert_eq!(apply(&opt_in, "نمونه گرفته شد"), "Specimen گرفته شد");
}

#[test]
fn domain_respiratory_care() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "آمبولی ریوی"), "PE");
    assert_eq!(apply(&engine, "سندرم زجر تنفسی حاد"), "ARDS");
}

#[test]
fn domain_cardiology() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "سابقه سکته قلبی دارد"), "سابقه MI دارد");
    assert_eq!(apply(&engine, "نوار قلب گرفته شد"), "ECG گرفته شد");
}

#[test]
fn domain_nephrology() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "لگنچه کلیه"), "Renal pelvis");
    assert_eq!(apply(&engine, "مجرای ادراری"), "Urethra");
}

#[test]
fn domain_pediatrics_is_preserved_not_guessed() {
    // The shipped rule table contains no dedicated pediatric terms. The
    // clinical-safety contract for an uncovered domain is preservation:
    // uncertain text is never replaced with a guessed clinical term.
    for engine in [make_engine(false), make_engine(true)] {
        for text in [
            "نوزاد سه روزه با وزن 2500 گرم",
            "کودک چهار ساله تب دارد",
            "شیرخوار با تغذیه مناسب",
        ] {
            assert_eq!(apply(&engine, text), normalize(text), "{text:?}");
        }
    }
}

#[test]
fn domain_obstetrics_and_gynecology() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "بارداری تایید شد"), "Pregnancy تایید شد");
    assert_eq!(apply(&engine, "بارداری خارج رحمی"), "Ectopic pregnancy");
}

#[test]
fn domain_neurology() {
    let engine = make_engine(false);
    assert_eq!(apply(&engine, "سکته مغزی اخیر"), "CVA اخیر");
    assert_eq!(apply(&engine, "حادثه عروق مغزی"), "CVA");
}

#[test]
fn domain_clinical_documentation_and_abbreviations() {
    let engine = make_engine(false);
    // Spoken abbreviation spellings normalize to one documented form.
    assert_eq!(apply(&engine, "سی سی یو"), "CCU");
    assert_eq!(apply(&engine, "سی-سی-یو"), "CCU");
    assert_eq!(apply(&engine, "سیسیو"), "CCU");
    // Documentation shorthand that is unsafe to auto-apply stays verbatim.
    assert_eq!(apply(&engine, "ناشتا"), "ناشتا");
}
