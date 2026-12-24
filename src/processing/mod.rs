//! Deterministic medical text processing for Persian/English clinical
//! dictation.
//!
//! This is the Rust port of the **verified text-processing behavior** of the
//! reference project <https://github.com/AmiraliGhamkhar/deepgram-fa-speech>
//! (`95c36d6c60defa41658f914e892888911c41dcfb`) — and only that: no cloud
//! STT, no Python runtime, no generative rewriting. Every transformation is
//! deterministic and auditable ([`Pipeline::process`] reports per-stage
//! timings; the rule set ships as `data/corrections.toml`).
//!
//! Stages (in order):
//! 1. [`normalize`] — Unicode NFKC, Arabic→Persian letterforms, digit glyph
//!    policy ([`normalize::DigitStyle`]), ZWNJ/ZWJ cleanup, whitespace runs,
//!    safe punctuation spacing.
//! 2. [`cleanup`] disfluencies — standalone fillers and adjacent exact word
//!    repeats removed (`processing.remove_fillers`, default on), never in or
//!    next to a protected numeric or negation span.
//! 3. ASR corrections — stable misrecognitions restored to their Persian
//!    spelling (`data/asr_corrections.toml`, same guards as terminology).
//! 4. [`terminology`] — categorized medical terminology rules matched by an
//!    overlap-aware Aho-Corasick matcher ([`fst`]: find all → filter →
//!    choose; space ≡ ZWNJ; ezafe aware) with clinical-safety guardrails: numeric spans ([`numbers`])
//!    and negation phrases ([`negation`]) are never rewritten, `unsafe`
//!    rules are never applied, `context_dependent` rules are opt-in.
//!    Then [`context`] (v0.3.1): the two rewrites that need a neighbour, a
//!    bare «زیر پوستی» / «زیرجلدی» written `SC` only next to a drug, dose or
//!    injection, and «سی سی» written `mL` only right after a number.
//! 5. [`formatter`] — written form only: number–unit spacing (`5 mg`),
//!    closed percent (`98%`), UCUM unit case (`mL`, `mg/dL`, `mmHg`), fixed
//!    symbols (`SpO2`, `HbA1c`). Fail-closed: never changes a digit.
//! 6. [`cleanup`] typography — Persian `، ؛ ؟` after Persian letters,
//!    Persian/Latin letter separation (ZWNJ-safe), punctuation spacing.
//!    Never edits inside a numeric span or next to a digit.
//! 7. [`fidelity`] guard (Step 1) — compares the final text with the
//!    normalized input: digit sequences, dose units ([`units`]), digit
//!    identifiers and negation cues must be identical. On a difference the
//!    affected sentence is re-run stage by stage, skipping every stage whose
//!    output breaks fidelity (falling back to the normalized sentence), and
//!    the event is logged (stage and kind only, never transcript text).
//!
//! [`bidi`] keeps logical, display and injected representations strictly
//! separate ([`bidi::TranscriptView`]); logical order is the canonical form.
//!
//! Clinical safety rules (binding):
//! * never infer a diagnosis from a measurement;
//! * never alter a dose, route, frequency, number or unit;
//! * never remove or reverse a negation;
//! * never replace ambiguous speech with a guessed clinical term;
//! * context-dependent and unsafe rules are disabled by default;
//! * every transformation is deterministic and auditable;
//! * no LLMs, generative AI or semantic rewriting.

pub mod bidi;
/// Disfluency removal and typography (Phase 4 cleanliness stage).
pub mod cleanup;
/// Context-gated rewrites: route «زیر پوستی» → SC next to a drug/dose,
/// «سی سی» → mL after a number (v0.3.1).
pub mod context;
/// Final fidelity guard: numbers, units, digit identifiers, negations.
pub mod fidelity;
/// Scientific-format stage: unit spacing/case, fixed symbols (Phase 5).
pub mod formatter;
pub mod fst;
/// Medical lexicon (`data/medical_lexicon.toml`): text-layer rules and the
/// decoder's bias phrases (v0.3.0).
pub mod lexicon;
pub mod negation;
pub mod normalize;
pub mod numbers;
pub mod review;
/// Spoken decimals («۳۸ ممیز پنج دهم») joined into written ones (38.5).
pub mod spoken_numbers;
pub mod terminology;
/// Shared unit lexicon (protection, formatter, fidelity guard).
pub mod units;

use std::collections::BTreeSet;
use std::time::Instant;

pub use bidi::TranscriptView;
pub use normalize::{DigitStyle, NormalizeOptions};

/// Failure to build a [`Pipeline`] (rule table parse or rule validation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineError {
    /// Shipped rule table could not be parsed.
    Table(String),
    /// A rule failed clinical-safety validation.
    Rule(terminology::RuleLoadError),
}

impl std::fmt::Display for PipelineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Table(e) => write!(f, "{e}"),
            Self::Rule(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PipelineError {}

impl From<terminology::RuleLoadError> for PipelineError {
    fn from(value: terminology::RuleLoadError) -> Self {
        Self::Rule(value)
    }
}

/// Outcome of [`Pipeline::process`]: the three text representations plus
/// per-stage timings in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineOutcome {
    /// Final logical text (terminology applied). Canonical transcript.
    pub text: String,
    /// Output of the normalize stage (before terminology).
    pub normalized: String,
    /// Logical/display/injected views of [`Self::text`].
    pub view: TranscriptView,
    /// `(stage_name, elapsed_ms)` in execution order.
    pub timings_ms: Vec<(&'static str, u64)>,
    /// Fidelity-guard reverts (empty in the normal case).
    pub guard_events: Vec<GuardEvent>,
}

/// One fidelity-guard revert: which sentence, which stage, what changed.
/// Carries no transcript text (safe to log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardEvent {
    /// 0-based sentence index in the normalized text.
    pub sentence: usize,
    /// Stage whose output was discarded (`"final"` = whole-sentence
    /// fallback to the normalized text).
    pub stage: &'static str,
    /// What the stage would have changed.
    pub violation: fidelity::Violation,
}

/// How terminology rules write a scientific term (`processing.term_style`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TermStyle {
    /// Only the English term (rule target) is written.
    #[default]
    Replace,
    /// The dictated Persian words stay and the English term follows in
    /// parentheses: «فشار خون (BP)».
    Bilingual,
}

impl TermStyle {
    /// Parse the configuration value ("bilingual" | "replace").
    pub fn from_config(value: &str) -> Self {
        if value == "bilingual" {
            TermStyle::Bilingual
        } else {
            TermStyle::Replace
        }
    }
}

/// Deterministic medical text pipeline: normalize → disfluencies → ASR
/// corrections → terminology → format → typography.
pub struct Pipeline {
    options: NormalizeOptions,
    engine: terminology::TerminologyEngine,
    asr_fixes: terminology::TerminologyEngine,
    remove_fillers: bool,
    /// Digit identifiers the applied rule targets may introduce (`spo2`).
    allowed_identifiers: BTreeSet<String>,
}

fn allowed_identifiers(engines: &[&terminology::TerminologyEngine]) -> BTreeSet<String> {
    engines
        .iter()
        .flat_map(|e| e.active_rules().iter())
        .flat_map(|r| fidelity::signature(&r.target).identifiers)
        .collect()
}

/// The stable ASR-misrecognition corrections (`data/asr_corrections.toml`).
pub const ASR_CORRECTIONS_TOML: &str = include_str!("../../data/asr_corrections.toml");

/// Parses the ASR-correction table into raw rule dicts.
pub fn asr_correction_tables() -> Result<Vec<toml::Table>, String> {
    let doc: toml::Table =
        toml::from_str(ASR_CORRECTIONS_TOML).map_err(|e| format!("asr_corrections.toml: {e}"))?;
    let rules = doc
        .get("rules")
        .and_then(|v| v.as_array())
        .ok_or("asr_corrections.toml: missing [[rules]]")?;
    Ok(rules.iter().filter_map(|v| v.as_table().cloned()).collect())
}

fn asr_fix_engine(
    options: NormalizeOptions,
) -> Result<terminology::TerminologyEngine, PipelineError> {
    let mut engine = terminology::TerminologyEngine::new(options, false);
    let raw = asr_correction_tables().map_err(PipelineError::Table)?;
    engine.load(&raw)?;
    Ok(engine)
}

/// Rewriting stages after normalization, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Disfluencies,
    AsrCorrections,
    Terminology,
    Context,
    Format,
    Typography,
}

impl Stage {
    const ALL: [Stage; 6] = [
        Stage::Disfluencies,
        Stage::AsrCorrections,
        Stage::Terminology,
        Stage::Context,
        Stage::Format,
        Stage::Typography,
    ];

    fn timing_name(self) -> &'static str {
        match self {
            Stage::Disfluencies => "cleanup",
            Stage::AsrCorrections => "asr_corrections",
            Stage::Terminology => "terminology",
            Stage::Context => "context",
            Stage::Format => "format",
            Stage::Typography => "typography",
        }
    }
}

impl Pipeline {
    /// Builds the pipeline with the shipped rule set
    /// (`data/corrections.toml`, 841 rules, plus the rules derived from
    /// `data/medical_lexicon.toml`, [`lexicon`]).
    pub fn new(
        options: NormalizeOptions,
        enable_context_dependent: bool,
    ) -> Result<Self, PipelineError> {
        let mut engine = terminology::TerminologyEngine::new(options, enable_context_dependent);
        let mut raw = terminology::builtin_rule_tables().map_err(PipelineError::Table)?;
        // v0.3.0: rules derived from the medical lexicon for spoken forms and
        // written variants no table maps yet (existing decisions win).
        raw.extend(lexicon::builtin_rule_tables().map_err(PipelineError::Table)?);
        engine.load(&raw)?;
        let asr_fixes = asr_fix_engine(options)?;
        let allowed_identifiers = allowed_identifiers(&[&engine, &asr_fixes]);
        Ok(Self {
            options,
            engine,
            asr_fixes,
            remove_fillers: true,
            allowed_identifiers,
        })
    }

    /// Sets `processing.remove_fillers` (default `true`): standalone fillers
    /// and adjacent exact word repeats are removed before terminology.
    pub fn with_remove_fillers(mut self, remove_fillers: bool) -> Self {
        self.remove_fillers = remove_fillers;
        self
    }

    /// Builds the pipeline with an explicit rule table (tests).
    pub fn with_rules(
        options: NormalizeOptions,
        enable_context_dependent: bool,
        raw_rules: &[toml::Table],
    ) -> Result<Self, PipelineError> {
        let mut engine = terminology::TerminologyEngine::new(options, enable_context_dependent);
        engine.load(raw_rules)?;
        let asr_fixes = asr_fix_engine(options)?;
        let allowed_identifiers = allowed_identifiers(&[&engine, &asr_fixes]);
        Ok(Self {
            options,
            engine,
            asr_fixes,
            remove_fillers: true,
            allowed_identifiers,
        })
    }

    /// Runs the pipeline. Deterministic: same input and configuration always
    /// produce the same output.
    pub fn process(&self, text: &str) -> PipelineOutcome {
        let mut timings_ms = Vec::new();

        let started = Instant::now();
        let normalized = normalize::normalize_with(text, &self.options);
        timings_ms.push(("normalize", started.elapsed().as_millis() as u64));

        let mut stage_input = normalized.clone();
        for stage in Stage::ALL {
            let started = Instant::now();
            stage_input = self.run_stage(stage, &stage_input);
            timings_ms.push((stage.timing_name(), started.elapsed().as_millis() as u64));
        }

        // Final fidelity guard: the fast path compares the whole text once.
        let started = Instant::now();
        let mut guard_events = Vec::new();
        let final_text =
            match fidelity::check_texts(&normalized, &stage_input, &self.allowed_identifiers) {
                Ok(()) => stage_input,
                Err(_) => self.guarded_rerun(&normalized, &mut guard_events),
            };
        timings_ms.push(("guard", started.elapsed().as_millis() as u64));

        let started = Instant::now();
        let view = bidi::build_transcript_view(&final_text);
        timings_ms.push(("bidi", started.elapsed().as_millis() as u64));

        PipelineOutcome {
            text: final_text,
            normalized,
            view,
            timings_ms,
            guard_events,
        }
    }

    fn run_stage(&self, stage: Stage, text: &str) -> String {
        match stage {
            Stage::Disfluencies => {
                if self.remove_fillers {
                    cleanup::remove_disfluencies(text)
                } else {
                    text.to_string()
                }
            }
            Stage::AsrCorrections => self.asr_fixes.apply(text, &[]),
            Stage::Terminology => self.engine.apply(text, &[]),
            Stage::Context => context::apply(text),
            Stage::Format => formatter::format_scientific(text),
            Stage::Typography => cleanup::typography(text),
        }
    }

    /// Slow path of the guard: sentence by sentence, stage by stage. A stage
    /// whose output breaks fidelity for a sentence is skipped for that
    /// sentence (its input passes through); if the sentence still differs
    /// from its normalized form, the normalized sentence is used.
    fn guarded_rerun(&self, normalized: &str, events: &mut Vec<GuardEvent>) -> String {
        let mut out = String::with_capacity(normalized.len() + 16);
        for (index, (sentence, separator)) in fidelity::split_sentences(normalized)
            .into_iter()
            .enumerate()
        {
            let baseline = fidelity::signature(sentence);
            let mut current = sentence.to_string();
            for stage in Stage::ALL {
                let mut next = self.run_stage(stage, &current);
                // Rule stages: revert only the offending replacement(s).
                let engine = match stage {
                    Stage::AsrCorrections => Some(&self.asr_fixes),
                    Stage::Terminology => Some(&self.engine),
                    _ => None,
                };
                if let Some(engine) = engine
                    && fidelity::check(
                        &baseline,
                        &fidelity::signature(&next),
                        &self.allowed_identifiers,
                    )
                    .is_err()
                {
                    let accept = |candidate: &str| {
                        fidelity::check(
                            &baseline,
                            &fidelity::signature(candidate),
                            &self.allowed_identifiers,
                        )
                        .is_ok()
                    };
                    let (selective, reverted) = engine.apply_selective(&current, &accept);
                    if reverted > 0 {
                        let violation = fidelity::check(
                            &baseline,
                            &fidelity::signature(&next),
                            &self.allowed_identifiers,
                        )
                        .err()
                        .unwrap_or(fidelity::Violation::Numbers);
                        tracing::warn!(
                            sentence = index,
                            stage = stage.timing_name(),
                            reverted,
                            violation = violation.as_str(),
                            "fidelity guard reverted rule replacements"
                        );
                        events.push(GuardEvent {
                            sentence: index,
                            stage: stage.timing_name(),
                            violation,
                        });
                    }
                    next = selective;
                    if fidelity::check(
                        &baseline,
                        &fidelity::signature(&next),
                        &self.allowed_identifiers,
                    )
                    .is_ok()
                    {
                        current = next;
                        continue;
                    }
                }
                match fidelity::check(
                    &baseline,
                    &fidelity::signature(&next),
                    &self.allowed_identifiers,
                ) {
                    Ok(()) => current = next,
                    Err(violation) => {
                        tracing::warn!(
                            sentence = index,
                            stage = stage.timing_name(),
                            violation = violation.as_str(),
                            "fidelity guard reverted a stage"
                        );
                        events.push(GuardEvent {
                            sentence: index,
                            stage: stage.timing_name(),
                            violation,
                        });
                    }
                }
            }
            if let Err(violation) = fidelity::check(
                &baseline,
                &fidelity::signature(&current),
                &self.allowed_identifiers,
            ) {
                tracing::warn!(
                    sentence = index,
                    violation = violation.as_str(),
                    "fidelity guard fell back to the normalized sentence"
                );
                events.push(GuardEvent {
                    sentence: index,
                    stage: "final",
                    violation,
                });
                current = sentence.to_string();
            }
            out.push_str(&current);
            out.push_str(separator);
        }
        // Belt and braces: the joined text must still match as a whole.
        match fidelity::check_texts(normalized, &out, &self.allowed_identifiers) {
            Ok(()) => out,
            Err(violation) => {
                tracing::warn!(
                    violation = violation.as_str(),
                    "fidelity guard fell back to the normalized text"
                );
                events.push(GuardEvent {
                    sentence: usize::MAX,
                    stage: "final",
                    violation,
                });
                normalized.to_string()
            }
        }
    }

    /// Digit identifiers (`spo2`, `hba1c`, `q2h`) that applied rule targets
    /// may introduce; any other new one is a fidelity violation.
    pub fn allowed_identifiers(&self) -> &BTreeSet<String> {
        &self.allowed_identifiers
    }

    /// The terminology engine (rule counts, targeted rewriting).
    pub fn engine(&self) -> &terminology::TerminologyEngine {
        &self.engine
    }

    /// Sets `processing.term_style` (default [`TermStyle::Replace`]).
    /// ASR-misrecognition fixes always replace.
    pub fn with_term_style(mut self, style: TermStyle) -> Self {
        self.engine.gloss = style == TermStyle::Bilingual;
        self
    }

    /// The active term style.
    pub fn term_style(&self) -> TermStyle {
        if self.engine.gloss {
            TermStyle::Bilingual
        } else {
            TermStyle::Replace
        }
    }

    /// Whether filler/repeat removal is on.
    pub fn remove_fillers(&self) -> bool {
        self.remove_fillers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_example_measurement_is_never_a_diagnosis() {
        // Task invariant: "فشار خون بیمار ۱۴۰ روی ۹۰ است" must never become
        // "بیمار Hypertension دارد" — no rule may infer a diagnosis from a
        // measurement, and the numbers must survive.
        let pipeline = Pipeline::new(NormalizeOptions::default(), false).unwrap();
        let outcome =
            pipeline.process("فشار خون بیمار \u{06F1}\u{06F4}\u{06F0} روی \u{06F9}\u{06F0} است");
        assert!(outcome.text.contains("140 روی 90"), "{:?}", outcome.text);
        assert!(outcome.text.contains("فشار خون"), "{:?}", outcome.text);
        assert!(!outcome.text.contains("Hypertension"), "{:?}", outcome.text);
        assert!(!outcome.text.contains("HTN"), "{:?}", outcome.text);
        // The blood-pressure expression is one protected numeric span.
        let spans = numbers::find_numeric_spans(&outcome.normalized);
        let texts: Vec<&str> = spans
            .iter()
            .map(|s| &outcome.normalized[s.start..s.end])
            .collect();
        assert!(texts.contains(&"140 روی 90"), "{texts:?}");
    }

    #[test]
    fn bilingual_style_keeps_persian_and_adds_english() {
        let pipeline = Pipeline::new(NormalizeOptions::default(), true)
            .unwrap()
            .with_term_style(TermStyle::Bilingual);
        let out = pipeline
            .process("بیمار آسپرین مصرف می کند و فشار خون 120 روی 80 است")
            .text;
        assert!(out.contains("آسپرین (aspirin)"), "{out:?}");
        assert!(out.contains("فشار خون (BP)"), "{out:?}");
        // after the BP label the ratio takes the form notation (context stage)
        assert!(out.contains("(BP) 120/80"), "{out:?}");
        // Replace style (default) is unchanged.
        let replace = Pipeline::new(NormalizeOptions::default(), false).unwrap();
        let out = replace.process("بیمار آسپرین مصرف می کند").text;
        assert!(
            out.contains("aspirin") && !out.contains("آسپرین"),
            "{out:?}"
        );
    }

    #[test]
    fn pipeline_is_deterministic() {
        let pipeline = Pipeline::new(NormalizeOptions::default(), false).unwrap();
        let a = pipeline.process("بیمار دوز 500 mg IV و q8h دریافت کرد");
        let b = pipeline.process("بیمار دوز 500 mg IV و q8h دریافت کرد");
        assert_eq!(a.text, b.text);
        assert_eq!(a.normalized, b.normalized);
        assert_eq!(a.view, b.view);
    }
}
