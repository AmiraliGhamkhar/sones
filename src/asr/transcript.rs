//! Transcript assembly: provisional vs. committed text.
//!
//! Consumes the engine's [`AsrEvent`] stream and maintains the two text
//! layers the product distinguishes:
//!
//! * **committed** words — final, they never change again
//!   ([`AsrEvent::Committed`], or the whole-session rewrite
//!   [`AsrEvent::Replaced`]),
//! * **provisional** words — the current hypothesis of the open sentence
//!   ([`AsrEvent::Partial`]); replaced wholesale by the next partial and
//!   never mixed into committed output.
//!
//! [`AsrEvent::Language`] records the recognizer's language switches and
//! [`AsrEvent::EndOfTurn`] its turn-end diagnostics. [`Transcript::finish`]
//! seals the transcript after the engine's final events (graceful
//! finalization): provisional text is discarded, committed text is the
//! result.
//!
//! Logging policy: transcripts are medical dictation and are **never
//! logged**. [`Transcript::summary`] is the only loggable view — counts
//! and timings, no word text.

use super::{AsrEvent, Word};

/// Assembled transcript of one dictation session.
///
/// The buffer is **bounded**: committed words beyond the configured limit
/// drop the oldest and the truncation is counted and flagged (a bounded
/// transcript/recovery buffer — see [`Transcript::truncated_words`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    committed: Vec<Word>,
    provisional: Vec<Word>,
    language: Option<String>,
    end_of_turns: Vec<(f32, f32)>,
    finished: bool,
    max_words: usize,
    truncated_words: usize,
}

impl Default for Transcript {
    fn default() -> Self {
        Self::with_max_words(10_000)
    }
}

impl Transcript {
    /// Empty transcript with the default bound (10 000 committed words).
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty transcript with an explicit committed-word bound.
    pub fn with_max_words(max_words: usize) -> Self {
        Self {
            max_words: max_words.max(1),
            ..Self::default_fields()
        }
    }

    fn default_fields() -> Self {
        Self {
            committed: Vec::new(),
            provisional: Vec::new(),
            language: None,
            end_of_turns: Vec::new(),
            finished: false,
            max_words: 10_000,
            truncated_words: 0,
        }
    }

    /// Apply one engine event.
    pub fn apply(&mut self, event: AsrEvent) {
        match event {
            AsrEvent::Committed(words) => {
                // The partial of the open sentence may still show words
                // that just became final; drop the leading overlap so the
                // layers never double-print. The commit may extend past
                // the last partial (or be shorter) — trim the longest
                // common prefix.
                let n = words.len().min(self.provisional.len());
                if self.provisional[..n] == words[..n] {
                    self.provisional.drain(..n);
                }
                self.push_finals(words);
            }
            AsrEvent::Replaced(words) => {
                // TinyASR semantics: Replace rewrites ALL committed words
                // of the session.
                self.committed.clear();
                self.provisional.clear();
                self.push_finals(words);
            }
            AsrEvent::Partial { open, tail } => {
                self.provisional = open;
                self.provisional.extend(tail);
            }
            AsrEvent::Language(code) => self.language = Some(code),
            AsrEvent::EndOfTurn { at, p } => self.end_of_turns.push((at, p)),
        }
    }

    /// Append final words with duplicate protection: a word whose exact
    /// span and text (start, end, text) is already committed is dropped,
    /// so replayed segments never duplicate. Words with equal text but
    /// different spans are preserved ("very very"). Order and timestamps
    /// of kept words are untouched.
    fn push_finals(&mut self, words: Vec<Word>) {
        for w in words {
            let duplicate = self
                .committed
                .iter()
                .any(|c| c.start == w.start && c.end == w.end && c.text == w.text);
            if !duplicate {
                self.committed.push(w);
            }
        }
        if self.committed.len() > self.max_words {
            let over = self.committed.len() - self.max_words;
            self.committed.drain(..over);
            self.truncated_words += over;
        }
    }

    /// Apply a batch of events in order.
    pub fn extend(&mut self, events: &[AsrEvent]) {
        for event in events {
            self.apply(event.clone());
        }
    }

    /// Committed words so far (final).
    pub fn committed_words(&self) -> &[Word] {
        &self.committed
    }

    /// Current provisional hypothesis (not final).
    pub fn provisional_words(&self) -> &[Word] {
        &self.provisional
    }

    /// Committed text only — the dictation result.
    pub fn committed_text(&self) -> String {
        join_words(&self.committed)
    }

    /// Provisional text only (live display).
    pub fn provisional_text(&self) -> String {
        join_words(&self.provisional)
    }

    /// Committed + provisional (what a live overlay would show).
    pub fn display_text(&self) -> String {
        let mut text = self.committed_text();
        let provisional = self.provisional_text();
        if !provisional.is_empty() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&provisional);
        }
        text
    }

    /// Language code the recognizer last reported, if any.
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    /// End-of-turn diagnostics seen so far (`(at_s, p_finished)`).
    pub fn end_of_turns(&self) -> &[(f32, f32)] {
        &self.end_of_turns
    }

    /// True after [`Transcript::finish`] sealed the transcript.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Committed words dropped by the bounded buffer (0 = never truncated).
    pub fn truncated_words(&self) -> usize {
        self.truncated_words
    }

    /// The configured committed-word bound.
    pub fn max_words(&self) -> usize {
        self.max_words
    }

    /// Seal after the engine's final events: provisional text is
    /// discarded, committed text is final. Idempotent.
    pub fn finish(&mut self) {
        self.finished = true;
        self.provisional.clear();
    }

    /// Counts-only summary safe for logs (medical text never logged).
    pub fn summary(&self) -> String {
        format!(
            "{} committed words ({} chars), {} provisional, lang {}, {} turn-ends, {} truncated, {}",
            self.committed.len(),
            self.committed_text().chars().count(),
            self.provisional.len(),
            self.language.as_deref().unwrap_or("-"),
            self.end_of_turns.len(),
            self.truncated_words,
            if self.finished { "final" } else { "live" }
        )
    }
}

/// Join words with spaces, honouring the engine's `join` flag (units that
/// continue the previous word without a space).
fn join_words(words: &[Word]) -> String {
    let mut text = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 && !w.join {
            text.push(' ');
        }
        text.push_str(&w.text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str) -> Word {
        Word {
            text: text.into(),
            start: 0.0,
            end: 0.1,
            join: false,
        }
    }

    fn joined(text: &str) -> Word {
        Word {
            join: true,
            ..w(text)
        }
    }

    #[test]
    fn partials_are_provisional_until_committed() {
        let mut t = Transcript::new();
        t.apply(AsrEvent::Partial {
            open: vec![w("half"), w("dose")],
            tail: vec![w("of")],
        });
        assert_eq!(t.provisional_text(), "half dose of");
        assert_eq!(t.committed_text(), "");
        // Next partial replaces the previous one wholesale.
        t.apply(AsrEvent::Partial {
            open: vec![w("half"), w("dose")],
            tail: vec![w("of"), w("metformin")],
        });
        assert_eq!(t.provisional_text(), "half dose of metformin");
        // Committing the open sentence moves it to committed and trims
        // the now-stale provisional prefix.
        t.apply(AsrEvent::Committed(vec![w("half"), w("dose"), w("of")]));
        assert_eq!(t.committed_text(), "half dose of");
        assert_eq!(t.provisional_text(), "metformin");
        assert_eq!(t.display_text(), "half dose of metformin");
    }

    #[test]
    fn commit_without_matching_partial_still_appends() {
        let mut t = Transcript::new();
        t.apply(AsrEvent::Committed(vec![w("warfarin")]));
        assert_eq!(t.committed_text(), "warfarin");
        assert_eq!(t.provisional_text(), "");
    }

    #[test]
    fn replace_rewrites_all_committed_words() {
        let mut t = Transcript::new();
        t.apply(AsrEvent::Committed(vec![w("b"), w("c")]));
        t.apply(AsrEvent::Committed(vec![w("d")]));
        t.apply(AsrEvent::Partial {
            open: vec![w("e")],
            tail: vec![],
        });
        t.apply(AsrEvent::Replaced(vec![w("A"), w("B"), w("C")]));
        assert_eq!(t.committed_text(), "A B C");
        assert_eq!(t.provisional_text(), "");
    }

    #[test]
    fn join_flag_glues_units() {
        let mut t = Transcript::new();
        t.apply(AsrEvent::Committed(vec![w("کتاب"), joined("ها")]));
        assert_eq!(t.committed_text(), "کتابها");
    }

    #[test]
    fn language_and_eou_are_recorded() {
        let mut t = Transcript::new();
        t.apply(AsrEvent::Language("en".into()));
        t.apply(AsrEvent::EndOfTurn { at: 2.5, p: 0.9 });
        t.apply(AsrEvent::EndOfTurn { at: 5.0, p: 0.2 });
        assert_eq!(t.language(), Some("en"));
        assert_eq!(t.end_of_turns(), &[(2.5, 0.9), (5.0, 0.2)]);
    }

    #[test]
    fn finish_seals_and_discards_provisional() {
        let mut t = Transcript::new();
        t.apply(AsrEvent::Committed(vec![w("final")]));
        t.apply(AsrEvent::Partial {
            open: vec![w("not")],
            tail: vec![w("yet")],
        });
        t.finish();
        assert!(t.is_finished());
        assert_eq!(t.committed_text(), "final");
        assert_eq!(t.provisional_text(), "");
        assert_eq!(t.display_text(), "final");
        t.finish(); // idempotent
    }

    #[test]
    fn summary_never_contains_transcript_text() {
        let mut t = Transcript::new();
        t.apply(AsrEvent::Committed(vec![w("metformin"), w("500mg")]));
        t.apply(AsrEvent::Partial {
            open: vec![w("twice")],
            tail: vec![],
        });
        t.apply(AsrEvent::Language("en".into()));
        let summary = t.summary();
        assert!(!summary.contains("metformin"), "{summary}");
        assert!(!summary.contains("500mg"), "{summary}");
        assert!(!summary.contains("twice"), "{summary}");
        assert!(summary.contains("2 committed words"), "{summary}");
    }
}
