//! Phase 4 cleanliness stage: fillers, repeats, ASR corrections and
//! typography, with the clinical-safety negatives for every rule.

use sones::processing::cleanup::{remove_disfluencies, typography};
use sones::processing::{NormalizeOptions, Pipeline};

const ZWNJ: char = '\u{200C}';

fn pipeline() -> Pipeline {
    Pipeline::new(NormalizeOptions::default(), false).unwrap()
}

fn run(text: &str) -> String {
    pipeline().process(text).text
}

// ---------------------------------------------------------------- fillers

#[test]
fn persian_fillers_are_removed() {
    assert_eq!(remove_disfluencies("بیمار اِم تب دارد"), "بیمار تب دارد");
    assert_eq!(
        remove_disfluencies("بیمار اوم سرفه دارد"),
        "بیمار سرفه دارد"
    );
    assert_eq!(
        remove_disfluencies("ممم بیمار سرفه دارد"),
        "بیمار سرفه دارد"
    );
    assert_eq!(remove_disfluencies("بیمار اه سرفه دارد"), "بیمار سرفه دارد");
    assert_eq!(
        remove_disfluencies("اوم، بیمار سرفه دارد"),
        "بیمار سرفه دارد"
    );
}

#[test]
fn english_fillers_are_removed() {
    assert_eq!(
        remove_disfluencies("um the patient is stable"),
        "the patient is stable"
    );
    assert_eq!(
        remove_disfluencies("the patient uh is stable"),
        "the patient is stable"
    );
    assert_eq!(
        remove_disfluencies("the patient er is stable"),
        "the patient is stable"
    );
    assert_eq!(
        remove_disfluencies("Um, the patient is stable"),
        "the patient is stable"
    );
    assert_eq!(
        remove_disfluencies("patient is stable hmm."),
        "patient is stable."
    );
}

#[test]
fn utterance_initial_khob_only_at_sentence_start() {
    assert_eq!(remove_disfluencies("خب بیمار سرفه دارد"), "بیمار سرفه دارد");
    assert_eq!(
        remove_disfluencies("خب، بیمار سرفه دارد"),
        "بیمار سرفه دارد"
    );
    assert_eq!(
        remove_disfluencies("بیمار سرفه دارد. خب ندارد"),
        "بیمار سرفه دارد. خب ندارد",
        "next to a negation span the filler is kept"
    );
    assert_eq!(
        remove_disfluencies("بیمار سرفه دارد. خب حالش بهتر است"),
        "بیمار سرفه دارد. حالش بهتر است"
    );
    // Mid-sentence «خب» is a word, not an utterance-start filler.
    assert_eq!(remove_disfluencies("حال بیمار خب است"), "حال بیمار خب است");
    // «خوب» ("good") is never a filler.
    assert_eq!(remove_disfluencies("خوب است"), "خوب است");
}

#[test]
fn er_uppercase_is_emergency_room_and_kept() {
    assert_eq!(remove_disfluencies("sent to ER today"), "sent to ER today");
    assert_eq!(
        remove_disfluencies("بیمار به ER منتقل شد"),
        "بیمار به ER منتقل شد"
    );
}

#[test]
fn filler_next_to_number_or_unit_is_kept() {
    // "um" next to a number may be micrometres; never removed there.
    assert_eq!(remove_disfluencies("lesion 5 um wide"), "lesion 5 um wide");
    assert_eq!(
        remove_disfluencies("دوز 500 اوم میلی‌گرم"),
        "دوز 500 اوم میلی‌گرم"
    );
    assert_eq!(remove_disfluencies("اوم 500 میلی‌گرم"), "اوم 500 میلی‌گرم");
    // "mm" (millimetres) next to a number.
    assert_eq!(
        remove_disfluencies("lesion 3 mmm wide"),
        "lesion 3 mmm wide"
    );
}

#[test]
fn filler_next_to_negation_is_kept() {
    assert_eq!(remove_disfluencies("بیمار اوم ندارد"), "بیمار اوم ندارد");
    assert_eq!(remove_disfluencies("بدون اوم تب"), "بدون اوم تب");
}

#[test]
fn filler_carrying_sentence_end_moves_the_stop() {
    assert_eq!(
        remove_disfluencies("بیمار سرفه دارد اوم."),
        "بیمار سرفه دارد."
    );
    assert_eq!(
        remove_disfluencies("بیمار سرفه دارد، اوم."),
        "بیمار سرفه دارد."
    );
}

#[test]
fn filler_after_newline_keeps_the_line_break() {
    assert_eq!(
        remove_disfluencies("خط اول.\nاوم خط دوم"),
        "خط اول.\nخط دوم"
    );
}

#[test]
fn words_containing_filler_letters_are_kept() {
    for text in [
        "امروز بیمار آمد",
        "اهمیت دارد",
        "اوما",
        "ام آر آی انجام شد",
        "umbilical hernia",
        "erythema present",
        "mmHg",
    ] {
        assert_eq!(remove_disfluencies(text), text, "{text:?}");
    }
}

// ---------------------------------------------------------------- repeats

#[test]
fn adjacent_exact_repeats_collapse() {
    assert_eq!(remove_disfluencies("فشار فشار خون بالاست"), "فشار خون بالاست");
    assert_eq!(remove_disfluencies("فشار فشار فشار خون"), "فشار خون");
    assert_eq!(remove_disfluencies("the the patient"), "the patient");
    assert_eq!(remove_disfluencies("درد درد."), "درد.");
}

#[test]
fn repeats_with_punctuation_between_are_kept() {
    assert_eq!(remove_disfluencies("درد، درد"), "درد، درد");
    assert_eq!(remove_disfluencies("درد. درد"), "درد. درد");
}

#[test]
fn repeated_numbers_are_never_collapsed() {
    for text in [
        "5 5 میلی‌گرم",
        "دوز 10 10 واحد",
        "۱۰ ۱۰",
        "BP 120 120/80",
        "q8h q8h",
    ] {
        assert_eq!(
            remove_disfluencies(&sones::processing::normalize::normalize(text)),
            sones::processing::normalize::normalize(text),
            "{text:?}"
        );
    }
}

#[test]
fn repeat_next_to_number_or_unit_is_kept() {
    assert_eq!(remove_disfluencies("واحد واحد 10"), "واحد واحد 10");
    assert_eq!(
        remove_disfluencies("10 میلی‌گرم میلی‌گرم"),
        "10 میلی‌گرم میلی‌گرم"
    );
    assert_eq!(remove_disfluencies("500 mg mg"), "500 mg mg");
}

#[test]
fn negation_repeats_are_never_collapsed() {
    for text in [
        "نه نه درد ندارد",
        "بیمار نه نه",
        "no no pain",
        "ندارد ندارد",
        "بدون بدون تب",
        "منفی منفی",
        "هیچ هیچ",
    ] {
        assert_eq!(remove_disfluencies(text), text, "{text:?}");
    }
}

#[test]
fn persian_reduplication_is_kept() {
    for text in ["کم کم بهتر شد", "قطره قطره تجویز شود", "آرام آرام راه برود"]
    {
        assert_eq!(remove_disfluencies(text), text, "{text:?}");
    }
}

#[test]
fn spelled_out_letter_repeats_are_kept() {
    // «سی سی یو» is CCU: the repeated letter name must survive cleanup so
    // terminology can match it (Phase 6 corpus regression).
    assert_eq!(
        remove_disfluencies("بیمار در سی سی یو بستری شد"),
        "بیمار در سی سی یو بستری شد"
    );
    assert_eq!(run("بیمار در سی سی یو بستری شد"), "بیمار در CCU بستری شد");
    assert_eq!(remove_disfluencies("C C U"), "C C U");
    // Ordinary word repeats still collapse.
    assert_eq!(remove_disfluencies("بیمار بیمار تب دارد"), "بیمار تب دارد");
}

#[test]
fn zwnj_words_are_compared_exactly() {
    let text = format!("می{ZWNJ}کند می{ZWNJ}کند");
    assert_eq!(remove_disfluencies(&text), format!("می{ZWNJ}کند"));
    let mixed = format!("می{ZWNJ}کند میکند");
    assert_eq!(remove_disfluencies(&mixed), mixed);
}

// ---------------------------------------------------------- typography

#[test]
fn ascii_comma_after_persian_becomes_persian_comma() {
    assert_eq!(typography("بیمار, تب دارد"), "بیمار، تب دارد");
    assert_eq!(typography("تب,سرفه"), "تب، سرفه");
    assert_eq!(typography("آیا درد دارد?"), "آیا درد دارد؟");
    assert_eq!(typography("تب; سرفه"), "تب؛ سرفه");
}

#[test]
fn comma_in_latin_or_number_context_is_kept() {
    assert_eq!(typography("fever, cough"), "fever, cough");
    assert_eq!(typography("1,000 واحد"), "1,000 واحد");
    assert_eq!(typography("دوز,500"), "دوز,500");
    assert_eq!(typography("CBC, CRP"), "CBC, CRP");
}

#[test]
fn persian_and_latin_letters_are_separated() {
    assert_eq!(typography("بیمارIV دریافت کرد"), "بیمار IV دریافت کرد");
    assert_eq!(typography("در ICUبستری"), "در ICU بستری");
    assert_eq!(typography("CTها"), format!("CT{ZWNJ}ها"));
    assert_eq!(typography("MRIی مغز"), format!("MRI{ZWNJ}ی مغز"));
}

#[test]
fn script_separation_never_touches_numbers() {
    for text in ["دکستروز5 درصد", "BP120/80", "SpO2 98%", "q8h", "CO2"] {
        assert_eq!(typography(text), text, "{text:?}");
    }
}

#[test]
fn punctuation_spacing_is_tightened() {
    assert_eq!(typography("بیمار تب دارد ."), "بیمار تب دارد.");
    assert_eq!(typography("تب ، سرفه"), "تب، سرفه");
    assert_eq!(
        typography("بیمار تب دارد.سرفه ندارد"),
        "بیمار تب دارد. سرفه ندارد"
    );
    assert_eq!(typography("( درد )"), "(درد)");
    assert_eq!(typography("تب،سرفه"), "تب، سرفه");
}

#[test]
fn punctuation_spacing_never_touches_numbers() {
    for text in [
        "دما 38.5 درجه",
        "ساعت 10 : 30",
        "120 / 80",
        "e.g. fever",
        "i.v. route",
        "1,000",
        "3. بیمار",
    ] {
        assert_eq!(typography(text), text, "{text:?}");
    }
}

#[test]
fn zwnj_is_preserved_by_typography() {
    let text = format!("می{ZWNJ}شود، توده{ZWNJ}ای دیده نشد.");
    assert_eq!(typography(&text), text);
}

#[test]
fn typography_is_idempotent() {
    for text in [
        "بیمار, تب دارد",
        "CTها",
        "بیمار تب دارد.سرفه ندارد",
        "در ICUبستری , حالش خوب است ?",
    ] {
        let once = typography(text);
        assert_eq!(typography(&once), once, "{text:?}");
    }
}

// ------------------------------------------------------ full pipeline

#[test]
fn pipeline_removes_fillers_by_default_and_can_disable() {
    assert_eq!(run("اوم بیمار سرفه دارد"), "بیمار سرفه دارد");
    let off = Pipeline::new(NormalizeOptions::default(), false)
        .unwrap()
        .with_remove_fillers(false);
    assert_eq!(
        off.process("اوم بیمار سرفه دارد").text,
        "اوم بیمار سرفه دارد"
    );
}

#[test]
fn pipeline_never_alters_digits_doses_or_negations() {
    for (input, must) in [
        ("اوم متفورمین 500 میلی‌گرم", "500"),
        ("بیمار تب ندارد", "ندارد"),
        ("نه نه درد ندارد", "نه نه"),
        ("فشار خون 120 روی 80 است", "120 روی 80"),
        ("دمای بدن ۳۸ ممیز پنج دهم درجه", "38.5"),
    ] {
        let out = run(input);
        assert!(out.contains(must), "{input:?} -> {out:?}");
    }
}

#[test]
fn asr_corrections_restore_benchmark_misrecognitions() {
    assert!(
        run("همو گلوبین 11.2 گرم در دستیلی‌تر است").starts_with("هموگلوبین 11.2 گرم در دسی‌لیتر")
    );
    assert!(run("همو گلوبین ایوانسی 7.2 درصد است").contains("HbA1c"));
    assert!(run("اشبای اکسیژن 94 درصد").contains("SpO2"));
    // v0.3.0: the restored Persian spelling is then written as the English
    // clinical term by the medical lexicon (2026-12-12 decision).
    assert!(run("تشخیص احتمالی پنامونی سمت چپ").contains("pneumonia"));
    assert!(run("سیتی اسکن مغز").starts_with("CT scan"));
    assert!(run("بیمار به پنیسیلین حساسیت دارد").contains("پنی\u{200C}سیلین"));
}

#[test]
fn asr_corrections_leave_real_words_alone() {
    // «عدم» is a negation word and «آدم» a common word: never «ادم».
    assert!(run("عدم اندام تحتانی").starts_with("عدم"));
    assert!(run("آدم سالم").starts_with("آدم"));
    // Route words are never guessed.
    assert!(run("آنتی‌بیوتیک ولیدی شروع شد").contains("ولیدی"));
}

#[test]
fn asr_correction_table_parses_and_every_rule_is_safe_lexical() {
    let raw = sones::processing::asr_correction_tables().unwrap();
    assert!(raw.len() >= 10);
    for rule in &raw {
        assert_eq!(
            rule.get("category").and_then(|v| v.as_str()),
            Some("safe_lexical"),
            "{rule:?}"
        );
        assert!(rule.get("evidence").is_some(), "{rule:?}");
        let from = rule.get("from").and_then(|v| v.as_str()).unwrap();
        assert!(!from.chars().any(|c| c.is_numeric()), "{rule:?}");
    }
}

#[test]
fn pipeline_is_idempotent_on_cleaned_text() {
    let p = pipeline();
    for text in [
        "اوم فشار فشار خون بیمار, 120 روی 80 است",
        "خب بیمارIV دریافت کرد . تب ندارد",
        "um the the patient er has no fever",
    ] {
        let once = p.process(text).text;
        assert_eq!(p.process(&once).text, once, "{text:?}");
    }
}

#[derive(serde::Deserialize)]
struct Corpus {
    cases: Vec<CorpusCase>,
}

#[derive(serde::Deserialize)]
struct CorpusCase {
    input: String,
}

fn digit_runs(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Every regression-corpus case, raw and with fillers/repeats/ASCII commas
/// injected around it, keeps its digit runs and its negation markers.
#[test]
fn cleanup_preserves_digits_and_negations_over_the_regression_corpus() {
    use sones::processing::negation::find_negation_spans;
    use sones::processing::normalize::normalize;
    let corpus: Corpus =
        toml::from_str(include_str!("data/medical_regression_corpus.toml")).unwrap();
    let p = pipeline();
    for case in &corpus.cases {
        for variant in [
            case.input.clone(),
            format!("اوم {}", case.input),
            format!("خب، {} اِم.", case.input),
            format!("um {}, uh", case.input),
        ] {
            let normalized = normalize(&variant);
            let out = p.process(&variant).text;
            assert_eq!(
                digit_runs(&out),
                digit_runs(&normalized),
                "{variant:?} -> {out:?}"
            );
            let neg_in: Vec<&str> = find_negation_spans(&normalized)
                .into_iter()
                .map(|(s, e)| &normalized[s..e])
                .collect();
            for marker in neg_in {
                assert!(
                    out.contains(marker),
                    "{variant:?} lost {marker:?} -> {out:?}"
                );
            }
        }
    }
}
