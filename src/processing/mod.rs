//! Deterministic text processing pipeline.
//!
//! Contract (preserved from the reference implementation): stages are small,
//! deterministic and ordered; each receives a mutable [`Utterance`] and may
//! rewrite it. There is no model, no network and no scoring anywhere in the
//! chain — the same input must always produce the same output. The full
//! normalize/numbers/negation/terminology port lands in Phase 2; this module
//! establishes the stage boundary and one safe built-in stage.

use std::time::Instant;

/// One utterance travelling through the pipeline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Utterance {
    /// Transcript as recognized (logical order).
    pub text: String,
    /// Per-stage wall-clock cost in milliseconds, in execution order.
    pub timings_ms: Vec<(&'static str, u64)>,
}

impl Utterance {
    /// Wrap raw recognized text.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            timings_ms: Vec::new(),
        }
    }
}

/// A single deterministic transformation of an utterance.
pub trait Stage {
    /// Stage name (for logs and [`Utterance::timings_ms`]).
    fn name(&self) -> &'static str;
    /// Transform the utterance in place.
    fn apply(&self, utterance: &mut Utterance);
}

/// Ordered sequence of stages applied to every final utterance.
#[derive(Default)]
pub struct Pipeline {
    stages: Vec<Box<dyn Stage>>,
}

impl Pipeline {
    /// Empty pipeline (identity transformation).
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a stage.
    pub fn with_stage(mut self, stage: impl Stage + 'static) -> Self {
        self.stages.push(Box::new(stage));
        self
    }

    /// Stage names in execution order.
    pub fn stage_names(&self) -> Vec<&'static str> {
        self.stages.iter().map(|s| s.name()).collect()
    }

    /// Run every stage in order, recording timings.
    pub fn run(&self, utterance: &mut Utterance) {
        for stage in &self.stages {
            let started = Instant::now();
            stage.apply(utterance);
            utterance
                .timings_ms
                .push((stage.name(), started.elapsed().as_millis() as u64));
        }
    }
}

/// Collapses runs of plain whitespace to single spaces and trims the ends.
///
/// Mirrors the safe whitespace rules of the reference `normalize` stage:
/// whitespace runs collapse, but nothing else (notably ZWNJ, U+200C) is
/// ever touched — deleting a ZWNJ would change the word.
#[derive(Debug, Default, Clone, Copy)]
pub struct WhitespaceStage;

impl Stage for WhitespaceStage {
    fn name(&self) -> &'static str {
        "whitespace"
    }

    fn apply(&self, utterance: &mut Utterance) {
        let mut out = String::with_capacity(utterance.text.len());
        let mut last_was_space = false;
        for ch in utterance.text.trim().chars() {
            if ch.is_whitespace() && ch != '\u{200c}' {
                if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            } else {
                out.push(ch);
                last_was_space = false;
            }
        }
        utterance.text = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_stage_collapses_and_trims_without_touching_zwnj() {
        let stage = WhitespaceStage;
        let mut u = Utterance::new("  فشار   خون\u{200c} بالا  120/80  ");
        stage.apply(&mut u);
        assert_eq!(u.text, "فشار خون\u{200c} بالا 120/80");
    }

    #[test]
    fn pipeline_runs_stages_in_order_and_records_timings() {
        let pipeline = Pipeline::new().with_stage(WhitespaceStage);
        assert_eq!(pipeline.stage_names(), ["whitespace"]);
        let mut u = Utterance::new("  a   b  ");
        pipeline.run(&mut u);
        assert_eq!(u.text, "a b");
        assert_eq!(u.timings_ms.len(), 1);
        assert_eq!(u.timings_ms[0].0, "whitespace");
    }

    #[test]
    fn pipeline_is_deterministic() {
        let pipeline = Pipeline::new().with_stage(WhitespaceStage);
        let mut a = Utterance::new("x   y");
        let mut b = Utterance::new("x   y");
        pipeline.run(&mut a);
        pipeline.run(&mut b);
        assert_eq!(a.text, b.text);
    }
}
