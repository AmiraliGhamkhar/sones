//! Aggregation and the Markdown / JSON reports of `sones eval run`.
//!
//! Reports contain sample ids, counts, rates and timings only — never a
//! reference, a transcript or audio.

use std::collections::{BTreeMap, BTreeSet};

use super::metrics::{SampleKind, SampleScore, percentile, ratio};
use super::split::Split;

/// One scored recording.
#[derive(Debug, Clone)]
pub struct SampleResult {
    /// Sample id (file stem).
    pub id: String,
    /// Speaker pseudonym.
    pub speaker: String,
    /// Role category.
    pub role: String,
    /// Microphone label.
    pub device: String,
    /// Room label.
    pub room: String,
    /// Script category (sentences) or control kind (controls).
    pub category: String,
    /// Scoring kind.
    pub kind: SampleKind,
    /// Scores.
    pub score: SampleScore,
    /// Audio length in seconds.
    pub audio_s: f64,
    /// Wall time of the streaming decode in milliseconds.
    pub decode_ms: f64,
    /// End of audio → final transcript (engine finalization) in ms.
    pub finalize_ms: f64,
    /// Time to the first partial result in ms, if any.
    pub first_partial_ms: Option<f64>,
    /// Text pipeline time in ms.
    pub pipeline_ms: f64,
}

impl SampleResult {
    fn is_sentence(&self) -> bool {
        matches!(
            self.kind,
            SampleKind::Sentence | SampleKind::GeneralSentence
        )
    }
}

/// Summed counts over a group of samples.
#[derive(Debug, Clone, Default)]
pub struct Aggregate {
    /// Script sentences in the group.
    pub sentences: usize,
    /// Word errors (final).
    pub word_errors: usize,
    /// Reference words (final).
    pub ref_words: usize,
    /// Character errors (final).
    pub char_errors: usize,
    /// Reference characters (final).
    pub ref_chars: usize,
    /// Raw recognizer word errors.
    pub raw_word_errors: usize,
    /// Raw reference words.
    pub raw_ref_words: usize,
    /// Expected medical terms.
    pub terms_expected: usize,
    /// Predicted lexicon terms.
    pub terms_predicted: usize,
    /// Matched terms.
    pub terms_matched: usize,
    /// Pipeline-from-reference matched terms (ceiling).
    pub terms_oracle_matched: usize,
    /// Reference numbers.
    pub numbers_expected: usize,
    /// Matched numbers.
    pub numbers_matched: usize,
    /// Sentences with at least one number.
    pub number_samples: usize,
    /// Of those, exact sequence matches.
    pub number_samples_exact: usize,
    /// Dose sentences.
    pub dose_samples: usize,
    /// Of those, fully correct.
    pub dose_samples_exact: usize,
    /// Negation cues expected.
    pub negations_expected: usize,
    /// Negation cues kept.
    pub negations_preserved: usize,
    /// Negation cue insertions.
    pub negation_insertions: usize,
}

impl Aggregate {
    /// Sum the sentence samples of `results`.
    pub fn of<'a, I: IntoIterator<Item = &'a SampleResult>>(results: I) -> Aggregate {
        let mut a = Aggregate::default();
        for r in results.into_iter().filter(|r| r.is_sentence()) {
            let s = &r.score;
            a.sentences += 1;
            a.word_errors += s.word_errors;
            a.ref_words += s.ref_words;
            a.char_errors += s.char_errors;
            a.ref_chars += s.ref_chars;
            a.raw_word_errors += s.raw_word_errors;
            a.raw_ref_words += s.raw_ref_words;
            a.terms_expected += s.terms_expected;
            a.terms_predicted += s.terms_predicted;
            a.terms_matched += s.terms_matched;
            a.terms_oracle_matched += s.terms_oracle_matched;
            a.numbers_expected += s.numbers_expected;
            a.numbers_matched += s.numbers_matched;
            if s.numbers_expected > 0 {
                a.number_samples += 1;
                a.number_samples_exact += usize::from(s.numbers_exact);
            }
            if s.dose_scored {
                a.dose_samples += 1;
                a.dose_samples_exact += usize::from(s.dose_exact);
            }
            a.negations_expected += s.negations_expected;
            a.negations_preserved += s.negations_preserved;
            a.negation_insertions += s.negation_insertions;
        }
        a
    }

    /// WER (final text).
    pub fn wer(&self) -> Option<f64> {
        ratio(self.word_errors, self.ref_words)
    }
    /// CER (final text).
    pub fn cer(&self) -> Option<f64> {
        ratio(self.char_errors, self.ref_chars)
    }
    /// WER of the raw recognizer output against the verbatim reference.
    pub fn raw_wer(&self) -> Option<f64> {
        ratio(self.raw_word_errors, self.raw_ref_words)
    }
    /// Medical-term recall.
    pub fn term_recall(&self) -> Option<f64> {
        ratio(self.terms_matched, self.terms_expected)
    }
    /// Medical-term precision.
    pub fn term_precision(&self) -> Option<f64> {
        ratio(self.terms_matched, self.terms_predicted)
    }
    /// Term recall of the pipeline on the perfect transcript (ceiling).
    pub fn term_recall_ceiling(&self) -> Option<f64> {
        ratio(self.terms_oracle_matched, self.terms_expected)
    }
    /// Share of reference numbers found.
    pub fn number_recall(&self) -> Option<f64> {
        ratio(self.numbers_matched, self.numbers_expected)
    }
    /// Share of number-bearing sentences with all numbers exact, in order.
    pub fn number_exact_rate(&self) -> Option<f64> {
        ratio(self.number_samples_exact, self.number_samples)
    }
    /// Share of dose sentences fully correct.
    pub fn dose_exact_rate(&self) -> Option<f64> {
        ratio(self.dose_samples_exact, self.dose_samples)
    }
    /// Share of negation cues kept.
    pub fn negation_preservation(&self) -> Option<f64> {
        ratio(self.negations_preserved, self.negations_expected)
    }
}

/// Run metadata printed at the top of both reports.
#[derive(Debug, Clone, Default)]
pub struct RunInfo {
    /// Split evaluated.
    pub split: Option<Split>,
    /// Release label (test runs).
    pub release: String,
    /// sones version.
    pub version: String,
    /// Build commit.
    pub commit: String,
    /// Settings that change results (`key = value`), in order.
    pub settings: Vec<(String, String)>,
    /// Script version.
    pub script_version: String,
    /// Fingerprint of `data/asr_corrections.toml`.
    pub corrections_fingerprint: String,
    /// Fingerprint of the manifest file.
    pub manifest_fingerprint: String,
    /// Unix time of the run.
    pub run_unix: u64,
    /// Model load time in ms.
    pub model_load_ms: f64,
}

/// Hallucination gate outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Controls present and nothing hallucinated.
    Pass,
    /// At least one hallucinated word or term.
    Fail,
    /// No negative controls in this split.
    NotMeasured,
}

impl Gate {
    /// Report spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Gate::Pass => "pass",
            Gate::Fail => "fail",
            Gate::NotMeasured => "not_measured",
        }
    }
}

/// Everything a report shows.
#[derive(Debug, Clone)]
pub struct Report {
    /// Metadata.
    pub info: RunInfo,
    /// All scored samples.
    pub results: Vec<SampleResult>,
}

/// Clinically dangerous findings (sample ids only).
#[derive(Debug, Clone, Default)]
pub struct Findings {
    /// A negation cue was lost.
    pub missed_negation: Vec<String>,
    /// A negation cue appeared that the reference does not have.
    pub inserted_negation: Vec<String>,
    /// Numbers differ from the reference.
    pub number_mismatch: Vec<String>,
    /// Dose sentence not fully correct.
    pub dose_mismatch: Vec<String>,
    /// Words or medical terms on a negative control / general sentence.
    pub hallucination: Vec<String>,
}

impl Report {
    /// Aggregate over all sentences.
    pub fn overall(&self) -> Aggregate {
        Aggregate::of(&self.results)
    }

    /// Aggregates per value of `key` (role, device, room, category).
    pub fn grouped(&self, key: fn(&SampleResult) -> &str) -> BTreeMap<String, Aggregate> {
        let mut values = BTreeSet::new();
        for r in self.results.iter().filter(|r| r.is_sentence()) {
            values.insert(key(r).to_string());
        }
        values
            .into_iter()
            .map(|v| {
                let agg = Aggregate::of(self.results.iter().filter(|r| key(r) == v));
                (v, agg)
            })
            .collect()
    }

    /// Hallucinated words on non-speech controls.
    pub fn hallucinated_words(&self) -> usize {
        self.results
            .iter()
            .map(|r| r.score.hallucinated_words)
            .sum()
    }

    /// Hallucinated medical terms on non-medical speech.
    pub fn hallucinated_terms(&self) -> usize {
        self.results
            .iter()
            .map(|r| r.score.hallucinated_terms)
            .sum()
    }

    /// Number of samples of `kind`.
    pub fn count(&self, kind: SampleKind) -> usize {
        self.results.iter().filter(|r| r.kind == kind).count()
    }

    /// Hallucination gate.
    pub fn gate(&self) -> Gate {
        let controls =
            self.count(SampleKind::NonSpeechControl) + self.count(SampleKind::NonmedicalControl);
        if self.hallucinated_words() + self.hallucinated_terms() > 0 {
            Gate::Fail
        } else if controls == 0 {
            Gate::NotMeasured
        } else {
            Gate::Pass
        }
    }

    /// Ids of samples with clinically dangerous errors.
    pub fn findings(&self) -> Findings {
        let mut f = Findings::default();
        for r in &self.results {
            let s = &r.score;
            if s.negations_preserved < s.negations_expected {
                f.missed_negation.push(r.id.clone());
            }
            if s.negation_insertions > 0 {
                f.inserted_negation.push(r.id.clone());
            }
            if r.is_sentence() && s.numbers_expected > 0 && !s.numbers_exact {
                f.number_mismatch.push(r.id.clone());
            }
            if s.dose_scored && !s.dose_exact {
                f.dose_mismatch.push(r.id.clone());
            }
            if s.hallucinated_words + s.hallucinated_terms > 0 {
                f.hallucination.push(r.id.clone());
            }
        }
        f
    }

    fn latency(&self) -> Latency {
        let speech: Vec<&SampleResult> = self.results.iter().filter(|r| r.audio_s > 0.0).collect();
        let fin: Vec<f64> = speech
            .iter()
            .map(|r| r.finalize_ms + r.pipeline_ms)
            .collect();
        let rtf: Vec<f64> = speech
            .iter()
            .map(|r| r.decode_ms / 1e3 / r.audio_s)
            .collect();
        let first: Vec<f64> = speech.iter().filter_map(|r| r.first_partial_ms).collect();
        let pipe: Vec<f64> = speech.iter().map(|r| r.pipeline_ms).collect();
        Latency {
            final_p50_ms: percentile(&fin, 50.0),
            final_p95_ms: percentile(&fin, 95.0),
            final_max_ms: percentile(&fin, 100.0),
            rtf_mean: (!rtf.is_empty()).then(|| rtf.iter().sum::<f64>() / rtf.len() as f64),
            rtf_p95: percentile(&rtf, 95.0),
            first_partial_p50_ms: percentile(&first, 50.0),
            pipeline_p95_ms: percentile(&pipe, 95.0),
            audio_s: speech.iter().map(|r| r.audio_s).sum(),
        }
    }

    fn speakers(&self) -> BTreeMap<String, BTreeSet<String>> {
        // role -> speakers
        let mut m: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for r in &self.results {
            m.entry(r.role.clone())
                .or_default()
                .insert(r.speaker.clone());
        }
        m
    }

    /// The JSON report.
    pub fn to_json(&self) -> String {
        let overall = self.overall();
        let lat = self.latency();
        let findings = self.findings();
        let roles = self.speakers();
        let speaker_count: usize = roles.values().map(BTreeSet::len).sum();
        let groups = J::Obj(vec![
            (
                "category".into(),
                group_json(&self.grouped(|r| &r.category)),
            ),
            ("role".into(), group_json(&self.grouped(|r| &r.role))),
            ("device".into(), group_json(&self.grouped(|r| &r.device))),
            ("room".into(), group_json(&self.grouped(|r| &r.room))),
        ]);
        let samples = J::Arr(self.results.iter().map(sample_json).collect());
        let ids = |v: &Vec<String>| J::Arr(v.iter().map(|s| J::Str(s.clone())).collect());
        let doc = J::Obj(vec![
            ("schema".into(), J::Str("sones-eval-report/1".into())),
            (
                "split".into(),
                J::Str(self.info.split.map(Split::as_str).unwrap_or("").into()),
            ),
            ("release".into(), J::Str(self.info.release.clone())),
            ("sones_version".into(), J::Str(self.info.version.clone())),
            ("commit".into(), J::Str(self.info.commit.clone())),
            (
                "settings".into(),
                J::Obj(
                    self.info
                        .settings
                        .iter()
                        .map(|(k, v)| (k.clone(), J::Str(v.clone())))
                        .collect(),
                ),
            ),
            (
                "script_version".into(),
                J::Str(self.info.script_version.clone()),
            ),
            (
                "asr_corrections_fingerprint".into(),
                J::Str(self.info.corrections_fingerprint.clone()),
            ),
            (
                "manifest_fingerprint".into(),
                J::Str(self.info.manifest_fingerprint.clone()),
            ),
            ("run_unix".into(), J::Int(self.info.run_unix)),
            (
                "model_load_ms".into(),
                J::Num(Some(self.info.model_load_ms)),
            ),
            (
                "counts".into(),
                J::Obj(vec![
                    ("speakers".into(), J::Int(speaker_count as u64)),
                    (
                        "speakers_by_role".into(),
                        J::Obj(
                            roles
                                .iter()
                                .map(|(k, v)| (k.clone(), J::Int(v.len() as u64)))
                                .collect(),
                        ),
                    ),
                    ("samples".into(), J::Int(self.results.len() as u64)),
                    (
                        "sentences".into(),
                        J::Int(
                            (self.count(SampleKind::Sentence)
                                + self.count(SampleKind::GeneralSentence))
                                as u64,
                        ),
                    ),
                    (
                        "non_speech_controls".into(),
                        J::Int(self.count(SampleKind::NonSpeechControl) as u64),
                    ),
                    (
                        "nonmedical_controls".into(),
                        J::Int(self.count(SampleKind::NonmedicalControl) as u64),
                    ),
                    ("audio_seconds".into(), J::Num(Some(lat.audio_s))),
                ]),
            ),
            ("overall".into(), agg_json(&overall)),
            (
                "hallucination".into(),
                J::Obj(vec![
                    (
                        "non_speech_words".into(),
                        J::Int(self.hallucinated_words() as u64),
                    ),
                    (
                        "nonmedical_terms".into(),
                        J::Int(self.hallucinated_terms() as u64),
                    ),
                    ("gate".into(), J::Str(self.gate().as_str().into())),
                ]),
            ),
            (
                "latency".into(),
                J::Obj(vec![
                    ("final_text_p50_ms".into(), J::Num(lat.final_p50_ms)),
                    ("final_text_p95_ms".into(), J::Num(lat.final_p95_ms)),
                    ("final_text_max_ms".into(), J::Num(lat.final_max_ms)),
                    (
                        "first_partial_p50_ms".into(),
                        J::Num(lat.first_partial_p50_ms),
                    ),
                    ("pipeline_p95_ms".into(), J::Num(lat.pipeline_p95_ms)),
                    ("rtf_mean".into(), J::Num(lat.rtf_mean)),
                    ("rtf_p95".into(), J::Num(lat.rtf_p95)),
                ]),
            ),
            ("groups".into(), groups),
            (
                "findings".into(),
                J::Obj(vec![
                    ("missed_negation".into(), ids(&findings.missed_negation)),
                    ("inserted_negation".into(), ids(&findings.inserted_negation)),
                    ("number_mismatch".into(), ids(&findings.number_mismatch)),
                    ("dose_mismatch".into(), ids(&findings.dose_mismatch)),
                    ("hallucination".into(), ids(&findings.hallucination)),
                ]),
            ),
            ("samples".into(), samples),
        ]);
        let mut out = String::new();
        doc.render(&mut out, 0);
        out.push('\n');
        out
    }

    /// The Markdown report.
    pub fn to_markdown(&self) -> String {
        let o = self.overall();
        let lat = self.latency();
        let f = self.findings();
        let roles = self.speakers();
        let split = self.info.split.map(Split::as_str).unwrap_or("?");
        let mut md = String::new();
        md.push_str(&format!(
            "# sones real-speech evaluation — {split} split\n\n"
        ));
        if self.info.split == Some(Split::Test) {
            md.push_str(&format!(
                "**Held-out test set, release `{}`.** Reported once per release; nothing may be tuned on these numbers.\n\n",
                self.info.release
            ));
        } else {
            md.push_str("Development set: the only data allowed for tuning.\n\n");
        }
        md.push_str("| | |\n|---|---|\n");
        md.push_str(&format!(
            "| sones | {} ({}) |\n",
            self.info.version, self.info.commit
        ));
        for (k, v) in &self.info.settings {
            md.push_str(&format!("| {k} | `{v}` |\n"));
        }
        md.push_str(&format!(
            "| script version | {} |\n| asr_corrections fingerprint | `{}` |\n| manifest fingerprint | `{}` |\n",
            self.info.script_version,
            self.info.corrections_fingerprint,
            self.info.manifest_fingerprint
        ));
        let speakers: usize = roles.values().map(BTreeSet::len).sum();
        let by_role = roles
            .iter()
            .map(|(k, v)| format!("{k} {}", v.len()))
            .collect::<Vec<_>>()
            .join(", ");
        md.push_str(&format!(
            "| speakers | {speakers} ({by_role}) |\n| sentences | {} |\n| controls | {} non-speech, {} non-medical speech |\n| audio | {:.1} min |\n\n",
            o.sentences,
            self.count(SampleKind::NonSpeechControl),
            self.count(SampleKind::NonmedicalControl),
            lat.audio_s / 60.0
        ));

        md.push_str("## Accuracy (final text: ASR + text pipeline)\n\n| Metric | Value | Counts |\n|---|---|---|\n");
        md.push_str(&format!(
            "| WER | {} | {} / {} words |\n",
            pct(o.wer()),
            o.word_errors,
            o.ref_words
        ));
        md.push_str(&format!(
            "| CER | {} | {} / {} chars |\n",
            pct(o.cer()),
            o.char_errors,
            o.ref_chars
        ));
        md.push_str(&format!(
            "| Raw recognizer WER (no pipeline, vs verbatim script) | {} | {} / {} |\n",
            pct(o.raw_wer()),
            o.raw_word_errors,
            o.raw_ref_words
        ));
        md.push_str(&format!(
            "| Medical-term recall | {} | {} / {} expected |\n",
            pct(o.term_recall()),
            o.terms_matched,
            o.terms_expected
        ));
        md.push_str(&format!(
            "| Medical-term precision | {} | {} / {} written |\n",
            pct(o.term_precision()),
            o.terms_matched,
            o.terms_predicted
        ));
        md.push_str(&format!(
            "| Term recall ceiling (pipeline on the perfect transcript) | {} | {} / {} |\n",
            pct(o.term_recall_ceiling()),
            o.terms_oracle_matched,
            o.terms_expected
        ));
        md.push_str(&format!(
            "| Numbers: sentence exact match | {} | {} / {} sentences |\n",
            pct(o.number_exact_rate()),
            o.number_samples_exact,
            o.number_samples
        ));
        md.push_str(&format!(
            "| Numbers: token recall | {} | {} / {} |\n",
            pct(o.number_recall()),
            o.numbers_matched,
            o.numbers_expected
        ));
        md.push_str(&format!(
            "| Doses: exact (numbers + drug/route/frequency terms) | {} | {} / {} |\n",
            pct(o.dose_exact_rate()),
            o.dose_samples_exact,
            o.dose_samples
        ));
        md.push_str(&format!(
            "| Negation preservation | {} | {} / {} cues |\n",
            pct(o.negation_preservation()),
            o.negations_preserved,
            o.negations_expected
        ));
        md.push_str(&format!(
            "| Negation insertions | {} | |\n\n",
            o.negation_insertions
        ));

        md.push_str(&format!(
            "## Negative controls\n\n| Check | Value |\n|---|---|\n| Words on silence / noise / cough+keyboard (must be 0) | {} |\n| Medical terms on non-medical speech (must be 0) | {} |\n| Gate | **{}** |\n\n",
            self.hallucinated_words(),
            self.hallucinated_terms(),
            self.gate().as_str()
        ));
        if self.gate() == Gate::NotMeasured {
            md.push_str("No negative controls in this split: record them before reporting.\n\n");
        }

        md.push_str("## Latency (offline replay)\n\n| Metric | Value |\n|---|---|\n");
        md.push_str(&format!(
            "| End of audio → final text, p50 / p95 / max | {} / {} / {} |\n",
            ms(lat.final_p50_ms),
            ms(lat.final_p95_ms),
            ms(lat.final_max_ms)
        ));
        md.push_str(&format!(
            "| First partial, p50 | {} |\n| Text pipeline, p95 | {} |\n| Real-time factor, mean / p95 | {} / {} |\n| Model load | {:.0} ms |\n\n",
            ms(lat.first_partial_p50_ms),
            ms(lat.pipeline_p95_ms),
            num(lat.rtf_mean),
            num(lat.rtf_p95),
            self.info.model_load_ms
        ));
        md.push_str("Recordings are replayed faster than real time, so these numbers are the processing cost, not the live wait; the live wait adds the end-of-utterance detection delay.\n\n");

        for (title, groups) in [
            ("category", self.grouped(|r| &r.category)),
            ("role", self.grouped(|r| &r.role)),
            ("device", self.grouped(|r| &r.device)),
            ("room", self.grouped(|r| &r.room)),
        ] {
            md.push_str(&format!(
                "## By {title}\n\n| {title} | sentences | WER | CER | term recall | term precision | numbers exact | negations kept |\n|---|---|---|---|---|---|---|---|\n"
            ));
            for (k, a) in &groups {
                md.push_str(&format!(
                    "| {k} | {} | {} | {} | {} | {} | {} | {} |\n",
                    a.sentences,
                    pct(a.wer()),
                    pct(a.cer()),
                    pct(a.term_recall()),
                    pct(a.term_precision()),
                    pct(a.number_exact_rate()),
                    pct(a.negation_preservation())
                ));
            }
            md.push('\n');
        }

        md.push_str("## Samples to review by ear (clinically dangerous errors)\n\nListen to each one and check its reference with a second person before drawing conclusions. Ids only; transcripts are never written to reports.\n\n");
        for (title, list) in [
            ("Missed negation", &f.missed_negation),
            ("Inserted negation", &f.inserted_negation),
            ("Number mismatch", &f.number_mismatch),
            ("Dose not exact", &f.dose_mismatch),
            ("Hallucination", &f.hallucination),
        ] {
            md.push_str(&format!("- **{title}** ({}): ", list.len()));
            if list.is_empty() {
                md.push_str("none");
            } else {
                md.push_str(
                    &list
                        .iter()
                        .map(|s| format!("`{s}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            md.push('\n');
        }
        md.push_str("\nLimits: read (not spontaneous) speech of invented sentences; see docs/real-speech-protocol.md.\n");
        md
    }
}

struct Latency {
    final_p50_ms: Option<f64>,
    final_p95_ms: Option<f64>,
    final_max_ms: Option<f64>,
    rtf_mean: Option<f64>,
    rtf_p95: Option<f64>,
    first_partial_p50_ms: Option<f64>,
    pipeline_p95_ms: Option<f64>,
    audio_s: f64,
}

fn pct(v: Option<f64>) -> String {
    v.map(|x| format!("{:.1}%", x * 100.0))
        .unwrap_or_else(|| "n/a".into())
}

fn ms(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.0} ms"))
        .unwrap_or_else(|| "n/a".into())
}

fn num(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.2}")).unwrap_or_else(|| "n/a".into())
}

fn agg_json(a: &Aggregate) -> J {
    let i = |v: usize| J::Int(v as u64);
    J::Obj(vec![
        ("sentences".into(), i(a.sentences)),
        ("wer".into(), J::Num(a.wer())),
        ("cer".into(), J::Num(a.cer())),
        ("raw_wer".into(), J::Num(a.raw_wer())),
        ("term_recall".into(), J::Num(a.term_recall())),
        ("term_precision".into(), J::Num(a.term_precision())),
        (
            "term_recall_ceiling".into(),
            J::Num(a.term_recall_ceiling()),
        ),
        ("number_exact_rate".into(), J::Num(a.number_exact_rate())),
        ("number_recall".into(), J::Num(a.number_recall())),
        ("dose_exact_rate".into(), J::Num(a.dose_exact_rate())),
        (
            "negation_preservation".into(),
            J::Num(a.negation_preservation()),
        ),
        ("negation_insertions".into(), i(a.negation_insertions)),
        ("word_errors".into(), i(a.word_errors)),
        ("ref_words".into(), i(a.ref_words)),
        ("char_errors".into(), i(a.char_errors)),
        ("ref_chars".into(), i(a.ref_chars)),
        ("terms_expected".into(), i(a.terms_expected)),
        ("terms_predicted".into(), i(a.terms_predicted)),
        ("terms_matched".into(), i(a.terms_matched)),
        ("numbers_expected".into(), i(a.numbers_expected)),
        ("numbers_matched".into(), i(a.numbers_matched)),
        ("dose_samples".into(), i(a.dose_samples)),
        ("negations_expected".into(), i(a.negations_expected)),
        ("negations_preserved".into(), i(a.negations_preserved)),
    ])
}

fn group_json(groups: &BTreeMap<String, Aggregate>) -> J {
    J::Obj(
        groups
            .iter()
            .map(|(k, a)| (k.clone(), agg_json(a)))
            .collect(),
    )
}

fn kind_str(kind: SampleKind) -> &'static str {
    match kind {
        SampleKind::Sentence => "sentence",
        SampleKind::GeneralSentence => "general_sentence",
        SampleKind::NonSpeechControl => "non_speech_control",
        SampleKind::NonmedicalControl => "nonmedical_control",
    }
}

fn sample_json(r: &SampleResult) -> J {
    let s = &r.score;
    let i = |v: usize| J::Int(v as u64);
    J::Obj(vec![
        ("id".into(), J::Str(r.id.clone())),
        ("speaker".into(), J::Str(r.speaker.clone())),
        ("role".into(), J::Str(r.role.clone())),
        ("device".into(), J::Str(r.device.clone())),
        ("room".into(), J::Str(r.room.clone())),
        ("category".into(), J::Str(r.category.clone())),
        ("kind".into(), J::Str(kind_str(r.kind).into())),
        ("word_errors".into(), i(s.word_errors)),
        ("ref_words".into(), i(s.ref_words)),
        ("char_errors".into(), i(s.char_errors)),
        ("ref_chars".into(), i(s.ref_chars)),
        ("raw_word_errors".into(), i(s.raw_word_errors)),
        ("terms_expected".into(), i(s.terms_expected)),
        ("terms_predicted".into(), i(s.terms_predicted)),
        ("terms_matched".into(), i(s.terms_matched)),
        ("numbers_expected".into(), i(s.numbers_expected)),
        ("numbers_matched".into(), i(s.numbers_matched)),
        ("numbers_exact".into(), J::Bool(s.numbers_exact)),
        (
            "dose_exact".into(),
            if s.dose_scored {
                J::Bool(s.dose_exact)
            } else {
                J::Null
            },
        ),
        ("negations_expected".into(), i(s.negations_expected)),
        ("negations_preserved".into(), i(s.negations_preserved)),
        ("negation_insertions".into(), i(s.negation_insertions)),
        ("hallucinated_words".into(), i(s.hallucinated_words)),
        ("hallucinated_terms".into(), i(s.hallucinated_terms)),
        ("audio_s".into(), J::Num(Some(r.audio_s))),
        ("decode_ms".into(), J::Num(Some(r.decode_ms))),
        ("finalize_ms".into(), J::Num(Some(r.finalize_ms))),
        ("first_partial_ms".into(), J::Num(r.first_partial_ms)),
        ("pipeline_ms".into(), J::Num(Some(r.pipeline_ms))),
    ])
}

/// Minimal JSON value (the crate has no JSON dependency).
#[derive(Debug, Clone)]
pub enum J {
    /// `null`.
    Null,
    /// `true` / `false`.
    Bool(bool),
    /// Unsigned integer.
    Int(u64),
    /// Float (`null` when `None` or not finite).
    Num(Option<f64>),
    /// String.
    Str(String),
    /// Array.
    Arr(Vec<J>),
    /// Object (keys in insertion order).
    Obj(Vec<(String, J)>),
}

/// JSON string literal for `s`.
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl J {
    /// Render with two-space indentation.
    pub fn render(&self, out: &mut String, indent: usize) {
        let pad = |n: usize| "  ".repeat(n);
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Int(v) => out.push_str(&v.to_string()),
            J::Num(Some(v)) if v.is_finite() => {
                let r = (v * 1e6).round() / 1e6;
                out.push_str(&format!("{r}"));
            }
            J::Num(_) => out.push_str("null"),
            J::Str(s) => out.push_str(&json_string(s)),
            J::Arr(items) if items.is_empty() => out.push_str("[]"),
            J::Arr(items) => {
                out.push_str("[\n");
                for (k, item) in items.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    item.render(out, indent + 1);
                    if k + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&pad(indent));
                out.push(']');
            }
            J::Obj(items) if items.is_empty() => out.push_str("{}"),
            J::Obj(items) => {
                out.push_str("{\n");
                for (k, (key, item)) in items.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    out.push_str(&json_string(key));
                    out.push_str(": ");
                    item.render(out, indent + 1);
                    if k + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&pad(indent));
                out.push('}');
            }
        }
    }
}
