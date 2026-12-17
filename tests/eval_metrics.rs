//! Metric computation of `sones eval run` on fixed text pairs and on the
//! synthetic fixtures in `tests/data` (Step 4).

use sones::eval::metrics::{
    Lexicon, SampleKind, ScoreInput, error_counts, extract_numbers, normalize_for_wer, score,
};
use sones::eval::report::{Gate, Report, RunInfo, SampleResult};
use sones::processing::{NormalizeOptions, Pipeline};

#[allow(clippy::too_many_arguments)]
fn input<'a>(
    kind: SampleKind,
    reference: &'a str,
    reference_final: &'a str,
    hyp_raw: &'a str,
    hyp_final: &'a str,
    terms: &'a [String],
    negations: &'a [String],
    is_dose: bool,
) -> ScoreInput<'a> {
    ScoreInput {
        kind,
        reference,
        reference_final,
        hyp_raw,
        hyp_final,
        expected_terms: terms,
        negations,
        is_dose,
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn normalization_matches_the_benchmark_rules() {
    assert_eq!(
        normalize_for_wer("  فشار، خون؛ ۱۲۰/۸۰ است. "),
        "فشار خون 120/80 است"
    );
    // Arabic yeh/kaf, ZWNJ, tatweel, case, decimal point between digits.
    assert_eq!(normalize_for_wer("مي‌كند"), "میکند");
    assert_eq!(normalize_for_wer("Aspirin 37.2 end."), "aspirin 37.2 end");
    assert_eq!(normalize_for_wer("۳۷٫۲"), "37.2");
}

#[test]
fn numbers_are_split_at_slashes_and_keep_decimals() {
    assert_eq!(
        extract_numbers("فشار 120/80 و 0.5 و ۳۷٫۲ و 5mg"),
        s(&["120", "80", "0.5", "37.2", "5"])
    );
    assert!(extract_numbers("بیمار تب ندارد").is_empty());
}

#[test]
fn lexicon_is_whole_word_case_sensitive_and_longest_first() {
    let lex = Lexicon::embedded();
    assert_eq!(
        lex.find("BP: 120/80 mmHg, HR: 88 bpm, SpO2: 98%"),
        s(&["BP", "mmHg", "HR", "bpm", "SpO2"])
    );
    assert_eq!(lex.find("گلوکز 180 mg/dL"), s(&["mg/dL"]));
    assert_eq!(
        lex.find("NANDA-I nursing diagnosis ثبت شد"),
        s(&["NANDA-I", "nursing diagnosis"])
    );
    assert!(lex.find("Bid ICUs MIS").is_empty());
    assert_eq!(lex.find("بیمار در ICU بستری شد"), s(&["ICU"]));
}

#[test]
fn hand_computed_dose_sample() {
    let lex = Lexicon::embedded();
    let terms = s(&["aspirin"]);
    let sc = score(
        &input(
            SampleKind::Sentence,
            "آسپرین 80 میلی‌گرم روزانه ادامه یابد",
            "aspirin 80 میلی‌گرم روزانه ادامه یابد",
            "آسپرین هشتاد میلی گرم روزانه ادامه یابد",
            "aspirin 18 میلی‌گرم IV روزانه ادامه یابد",
            &terms,
            &[],
            true,
        ),
        &lex,
    );
    // final: substitution 80→18 + insertion IV over 6 reference words.
    assert_eq!((sc.word_errors, sc.ref_words), (2, 6));
    // raw: 80→هشتاد, میلیگرم→میلی, + گرم.
    assert_eq!((sc.raw_word_errors, sc.raw_ref_words), (3, 6));
    assert_eq!(
        (sc.terms_expected, sc.terms_predicted, sc.terms_matched),
        (1, 2, 1)
    );
    assert_eq!(sc.terms_oracle_matched, 1);
    assert_eq!((sc.numbers_expected, sc.numbers_matched), (1, 0));
    assert!(!sc.numbers_exact);
    assert!(sc.dose_scored && !sc.dose_exact);
    assert_eq!(sc.hallucinated_terms, 0);
    let (_, _, ce, rc) = error_counts(
        "aspirin 80 میلی‌گرم روزانه ادامه یابد",
        "aspirin 18 میلی‌گرم IV روزانه ادامه یابد",
    );
    assert_eq!((sc.char_errors, sc.ref_chars), (ce, rc));
    // "80"→"18" is 2 character edits, the inserted "iv " is 3 more.
    assert_eq!(ce, 5);
}

#[test]
fn negations_lost_and_inserted() {
    let lex = Lexicon::embedded();
    let neg = s(&["ندارد"]);
    let lost = score(
        &input(
            SampleKind::Sentence,
            "بیمار تب ندارد",
            "بیمار تب ندارد",
            "بیمار تب دارد",
            "بیمار تب دارد",
            &[],
            &neg,
            false,
        ),
        &lex,
    );
    assert_eq!((lost.negations_expected, lost.negations_preserved), (1, 0));
    let inserted = score(
        &input(
            SampleKind::Sentence,
            "بیمار تب ندارد",
            "بیمار تب ندارد",
            "",
            "بیمار تب ندارد و سرفه ندارد",
            &[],
            &neg,
            false,
        ),
        &lex,
    );
    assert_eq!(inserted.negations_preserved, 1);
    assert_eq!(inserted.negation_insertions, 1);
    // A cue annotated twice must appear twice.
    let twice = s(&["ندارد", "ندارد"]);
    let half = score(
        &input(
            SampleKind::Sentence,
            "تنگی نفس ندارد و سرفه هم ندارد",
            "تنگی نفس ندارد و سرفه هم ندارد",
            "",
            "تنگی نفس ندارد و سرفه هم دارد",
            &[],
            &twice,
            false,
        ),
        &lex,
    );
    assert_eq!((half.negations_expected, half.negations_preserved), (2, 1));
}

#[test]
fn hallucinations_on_controls_and_general_speech() {
    let lex = Lexicon::embedded();
    let silent = score(
        &input(
            SampleKind::NonSpeechControl,
            "",
            "",
            "",
            "",
            &[],
            &[],
            false,
        ),
        &lex,
    );
    assert_eq!(silent.hallucinated_words, 0);
    let noisy = score(
        &input(
            SampleKind::NonSpeechControl,
            "",
            "",
            "و آره",
            "و آره",
            &[],
            &[],
            false,
        ),
        &lex,
    );
    assert_eq!(noisy.hallucinated_words, 2);
    let general = score(
        &input(
            SampleKind::GeneralSentence,
            "امروز هوا سرد است",
            "امروز هوا سرد است",
            "",
            "امروز ICU سرد است",
            &[],
            &[],
            false,
        ),
        &lex,
    );
    assert_eq!(general.hallucinated_terms, 1);
    // A medical sentence never counts as a hallucination.
    let medical = score(
        &input(
            SampleKind::Sentence,
            "امروز هوا سرد است",
            "امروز هوا سرد است",
            "",
            "امروز ICU سرد است",
            &[],
            &[],
            false,
        ),
        &lex,
    );
    assert_eq!(medical.hallucinated_terms, 0);
}

/// The synthetic fixtures in tests/data: a perfect transcript scores
/// perfectly, and corrupting a digit or a negation is caught.
#[test]
fn regression_corpus_perfect_and_corrupted_transcripts() {
    let corpus: toml::Table = toml::from_str(
        &std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data/medical_regression_corpus.toml"),
        )
        .unwrap(),
    )
    .unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    let lex = Lexicon::embedded();
    let p = Pipeline::new(NormalizeOptions::default(), false).unwrap();
    let mut checked_numbers = 0;
    for case in cases {
        let text = case["input"].as_str().unwrap();
        let fin = p.process(text).text;
        let expected: Vec<String> = case
            .get("must_contain")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .filter(|t| lex.contains(t))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let perfect = score(
            &input(
                SampleKind::Sentence,
                text,
                &fin,
                text,
                &fin,
                &expected,
                &[],
                false,
            ),
            &lex,
        );
        let id = case["id"].as_str().unwrap();
        assert_eq!(perfect.word_errors, 0, "{id}");
        assert_eq!(perfect.char_errors, 0, "{id}");
        assert_eq!(perfect.raw_word_errors, 0, "{id}");
        assert_eq!(perfect.terms_matched, perfect.terms_expected, "{id}");
        assert!(perfect.numbers_exact, "{id}");

        let numbers = extract_numbers(text);
        if let Some(first) = numbers.first() {
            // Change the first digit of the first number.
            let bumped: String = {
                let mut c: Vec<char> = first.chars().collect();
                c[0] = if c[0] == '9' {
                    '1'
                } else {
                    (c[0] as u8 + 1) as char
                };
                c.into_iter().collect()
            };
            let corrupted = fin.replacen(first.as_str(), &bumped, 1);
            if corrupted != fin {
                let bad = score(
                    &input(
                        SampleKind::Sentence,
                        text,
                        &fin,
                        text,
                        &corrupted,
                        &expected,
                        &[],
                        true,
                    ),
                    &lex,
                );
                assert!(!bad.numbers_exact, "{id}");
                assert!(!bad.dose_exact, "{id}");
                assert!(bad.word_errors >= 1, "{id}");
                checked_numbers += 1;
            }
        }
    }
    assert!(checked_numbers >= 5, "{checked_numbers}");
}

fn result(id: &str, kind: SampleKind, sc: sones::eval::metrics::SampleScore) -> SampleResult {
    SampleResult {
        id: id.into(),
        speaker: "S01".into(),
        role: "nurse".into(),
        device: "headset".into(),
        room: "quiet".into(),
        category: "medication".into(),
        kind,
        score: sc,
        audio_s: 3.0,
        decode_ms: 600.0,
        finalize_ms: 120.0,
        first_partial_ms: Some(400.0),
        pipeline_ms: 0.1,
    }
}

#[test]
fn reports_aggregate_and_never_contain_text() {
    let lex = Lexicon::embedded();
    let terms = s(&["aspirin"]);
    let neg = s(&["ندارد"]);
    let dose = score(
        &input(
            SampleKind::Sentence,
            "آسپرین 80 میلی‌گرم روزانه ادامه یابد",
            "aspirin 80 میلی‌گرم روزانه ادامه یابد",
            "آسپرین 80 میلی‌گرم روزانه ادامه یابد",
            "aspirin 80 میلی‌گرم روزانه ادامه یابد",
            &terms,
            &[],
            true,
        ),
        &lex,
    );
    let lost = score(
        &input(
            SampleKind::Sentence,
            "بیمار تب ندارد",
            "بیمار تب ندارد",
            "بیمار تب دارد",
            "بیمار تب دارد",
            &[],
            &neg,
            false,
        ),
        &lex,
    );
    let silence = score(
        &input(
            SampleKind::NonSpeechControl,
            "",
            "",
            "",
            "",
            &[],
            &[],
            false,
        ),
        &lex,
    );
    let report = Report {
        info: RunInfo {
            split: Some(sones::eval::Split::Dev),
            version: "test".into(),
            ..RunInfo::default()
        },
        results: vec![
            result("S01_quiet_headset_med_001", SampleKind::Sentence, dose),
            result("S01_quiet_headset_neg_001", SampleKind::Sentence, lost),
            result(
                "S01_quiet_headset_ctl_silence",
                SampleKind::NonSpeechControl,
                silence,
            ),
        ],
    };
    let o = report.overall();
    assert_eq!(o.sentences, 2);
    assert_eq!((o.word_errors, o.ref_words), (1, 9));
    assert_eq!(o.term_recall(), Some(1.0));
    assert_eq!(o.dose_exact_rate(), Some(1.0));
    assert_eq!(o.negation_preservation(), Some(0.0));
    assert_eq!(report.gate(), Gate::Pass);
    assert_eq!(
        report.findings().missed_negation,
        vec!["S01_quiet_headset_neg_001"]
    );

    let json = report.to_json();
    let md = report.to_markdown();
    for out in [&json, &md] {
        assert!(
            !out.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)),
            "report contains Persian text"
        );
        assert!(!out.contains("aspirin 80"));
    }
    assert!(json.trim_start().starts_with('{') && json.trim_end().ends_with('}'));
    assert_eq!(json.matches('{').count(), json.matches('}').count());
    assert!(json.contains("\"gate\": \"pass\""));
    assert!(md.contains("S01_quiet_headset_neg_001"));
}

#[test]
fn wav_writer_round_trips_16k_mono() {
    let dir = std::env::temp_dir().join(format!("sones-eval-wav-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tone.wav");
    let samples: Vec<f32> = (0..16_000)
        .map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin())
        .collect();
    sones::audio::wav::write_wav_pcm16_mono(&path, &samples, 16_000).unwrap();
    let info = sones::audio::wav::read_wav_info(&path).unwrap();
    assert_eq!(
        (info.sample_rate, info.channels, info.bits_per_sample),
        (16_000, 1, 16)
    );
    let (back, _) = sones::audio::read_wav_mono_16k(&path).unwrap();
    assert_eq!(back.len(), samples.len());
    assert!(back.iter().zip(&samples).all(|(a, b)| (a - b).abs() < 1e-4));
    assert!(!path.with_extension("wav.part").exists());
    std::fs::remove_dir_all(&dir).ok();
}
