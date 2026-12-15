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
//! 4. [`terminology`] — categorized longest-match medical terminology rules
//!    ([`fst`]) with clinical-safety guardrails: numeric spans ([`numbers`])
//!    and negation phrases ([`negation`]) are never rewritten, `unsafe`
//!    rules are never applied, `context_dependent` rules are opt-in.
//! 5. [`formatter`] — written form only: number–unit spacing (`5 mg`),
//!    closed percent (`98%`), UCUM unit case (`mL`, `mg/dL`, `mmHg`), fixed
//!    symbols (`SpO2`, `HbA1c`). Fail-closed: never changes a digit.
//! 6. [`cleanup`] typography — Persian `، ؛ ؟` after Persian letters,
//!    Persian/Latin letter separation (ZWNJ-safe), punctuation spacing.
//!    Never edits inside a numeric span or next to a digit.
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
/// Scientific-format stage: unit spacing/case, fixed symbols (Phase 5).
pub mod formatter;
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

impl Pipeline {
    /// Builds the pipeline with the shipped rule set
    /// (`data/corrections.toml`, 854 rules).
    pub fn new(
        options: NormalizeOptions,
        enable_context_dependent: bool,
    ) -> Result<Self, PipelineError> {
        let mut engine = terminology::TerminologyEngine::new(options, enable_context_dependent);
        let raw = terminology::builtin_rule_tables().map_err(PipelineError::Table)?;
        engine.load(&raw)?;
        Ok(Self {
            options,
            engine,
            asr_fixes: asr_fix_engine(options)?,
            remove_fillers: true,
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
        Ok(Self {
            options,
            engine,
            asr_fixes: asr_fix_engine(options)?,
            remove_fillers: true,
        })
    }

    /// Runs the pipeline. Deterministic: same input and configuration always
    /// produce the same output.
    pub fn process(&self, text: &str) -> PipelineOutcome {
        let mut timings_ms = Vec::new();

        let started = Instant::now();
        let normalized = normalize::normalize_with(text, &self.options);
        timings_ms.push(("normalize", started.elapsed().as_millis() as u64));

        let started = Instant::now();
        let cleaned = if self.remove_fillers {
            cleanup::remove_disfluencies(&normalized)
        } else {
            normalized.clone()
        };
        let corrected = self.asr_fixes.apply(&cleaned, &[]);
        timings_ms.push(("cleanup", started.elapsed().as_millis() as u64));

        let started = Instant::now();
        let terms = self.engine.apply(&corrected, &[]);
        timings_ms.push(("terminology", started.elapsed().as_millis() as u64));

        let started = Instant::now();
        let formatted = formatter::format_scientific(&terms);
        timings_ms.push(("format", started.elapsed().as_millis() as u64));

        let started = Instant::now();
        let final_text = cleanup::typography(&formatted);
        timings_ms.push(("typography", started.elapsed().as_millis() as u64));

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
        assert!(out.contains("120 روی 80"), "{out:?}");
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
