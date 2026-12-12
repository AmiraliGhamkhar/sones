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
//! 2. [`terminology`] — categorized longest-match medical terminology rules
//!    ([`fst`]) with clinical-safety guardrails: numeric spans ([`numbers`])
//!    and negation phrases ([`negation`]) are never rewritten, `unsafe`
//!    rules are never applied, `context_dependent` rules are opt-in.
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
pub mod fst;
pub mod negation;
pub mod normalize;
pub mod numbers;
/// Spoken decimals («۳۸ ممیز پنج دهم») joined into written ones (38.5).
pub mod spoken_numbers;
pub mod terminology;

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
}

/// Deterministic medical text pipeline: normalize → terminology.
pub struct Pipeline {
    options: NormalizeOptions,
    engine: terminology::TerminologyEngine,
}

impl Pipeline {
    /// Builds the pipeline with the shipped rule set
    /// (`data/corrections.toml`, 835 rules).
    pub fn new(
        options: NormalizeOptions,
        enable_context_dependent: bool,
    ) -> Result<Self, PipelineError> {
        let mut engine = terminology::TerminologyEngine::new(options, enable_context_dependent);
        let raw = terminology::builtin_rule_tables().map_err(PipelineError::Table)?;
        engine.load(&raw)?;
        Ok(Self { options, engine })
    }

    /// Builds the pipeline with an explicit rule table (tests).
    pub fn with_rules(
        options: NormalizeOptions,
        enable_context_dependent: bool,
        raw_rules: &[toml::Table],
    ) -> Result<Self, PipelineError> {
        let mut engine = terminology::TerminologyEngine::new(options, enable_context_dependent);
        engine.load(raw_rules)?;
        Ok(Self { options, engine })
    }

    /// Runs the pipeline. Deterministic: same input and configuration always
    /// produce the same output.
    pub fn process(&self, text: &str) -> PipelineOutcome {
        let mut timings_ms = Vec::new();

        let started = Instant::now();
        let normalized = normalize::normalize_with(text, &self.options);
        timings_ms.push(("normalize", started.elapsed().as_millis() as u64));

        let started = Instant::now();
        let final_text = self.engine.apply(&normalized, &[]);
        timings_ms.push(("terminology", started.elapsed().as_millis() as u64));

        let started = Instant::now();
        let view = bidi::build_transcript_view(&final_text);
        timings_ms.push(("bidi", started.elapsed().as_millis() as u64));

        PipelineOutcome {
            text: final_text,
            normalized,
            view,
            timings_ms,
        }
    }

    /// The terminology engine (rule counts, targeted rewriting).
    pub fn engine(&self) -> &terminology::TerminologyEngine {
        &self.engine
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
    fn pipeline_is_deterministic() {
        let pipeline = Pipeline::new(NormalizeOptions::default(), false).unwrap();
        let a = pipeline.process("بیمار دوز 500 mg IV و q8h دریافت کرد");
        let b = pipeline.process("بیمار دوز 500 mg IV و q8h دریافت کرد");
        assert_eq!(a.text, b.text);
        assert_eq!(a.normalized, b.normalized);
        assert_eq!(a.view, b.view);
    }
}
