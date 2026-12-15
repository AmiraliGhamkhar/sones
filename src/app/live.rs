//! Live (sentence-by-sentence, append-only) delivery bookkeeping.
//!
//! In `injection.mode = "live"` the application types each finished
//! sentence into the target captured at Start as soon as the recognizer
//! commits it, instead of typing everything once at Stop. Delivery is
//! **append-only** (owner decision D1): text that was typed is never
//! backspaced or rewritten. Provisional (partial) words are shown in the
//! overlay only and are never typed.
//!
//! This module holds the pure parts, so they are testable without audio,
//! threads or a platform:
//!
//! * [`LiveDelivery`] tracks how many committed words were already handed
//!   to delivery (an absolute offset that survives the bounded transcript's
//!   truncation), detects a whole-session `Replaced` rewrite of words that
//!   were already typed (flagged, never backspaced), and decides which
//!   committed words form the next ready segment;
//! * [`compose_segment`] joins a processed segment onto what was typed
//!   before: one separating space, no space before punctuation, no stray
//!   edge ZWNJ, and a closing full stop when the sentence has no terminal
//!   punctuation. Protected numeric spans are never modified.
//!
//! Logging policy: transcript text is never logged; only counts.

use crate::asr::Word;
use crate::injection::RefuseReason;
use crate::injection::injector::CommitReport;
use crate::processing::numbers::{find_numeric_spans, is_inside_numeric_span};

/// Zero-width non-joiner (Persian half-space).
const ZWNJ: char = '\u{200C}';

/// Marks that end a sentence.
const TERMINAL: &[char] = &['.', '!', '?', '…', '؟'];

/// Closing marks that may follow a sentence's terminal punctuation.
const CLOSERS: &[char] = &['"', '\'', '»', '”', '’', ')', ']', '}'];

/// Soft trailing punctuation replaced by a full stop at a sentence end.
const SOFT_END: &[char] = &[',', '،', ';', '؛', ':'];

/// Punctuation that is never preceded by a space.
const NO_SPACE_BEFORE: &[char] = &[
    '.', ',', '،', ';', '؛', ':', '!', '?', '؟', '…', ')', ']', '}', '»', '”', '’', '%',
];

/// True when `text` (one word or a whole segment) ends a sentence:
/// its last non-closing character is terminal punctuation.
pub fn ends_sentence(text: &str) -> bool {
    let trimmed = text.trim_end_matches(|c: char| c.is_whitespace() || c == ZWNJ);
    let core = trimmed.trim_end_matches(CLOSERS);
    core.ends_with(TERMINAL)
}

/// Join a processed segment onto previously delivered text.
///
/// * whitespace and edge ZWNJ are trimmed (a joiner next to a space or at a
///   sentence edge is meaningless and breaks Persian shaping);
/// * when `after_previous` is true a single leading space separates it from
///   the previous segment, except before punctuation; a segment that starts
///   with a protected numeric span always gets its space;
/// * a sentence without terminal punctuation gets a closing `.`; a trailing
///   comma/semicolon/colon is replaced by it unless that character belongs
///   to a protected numeric span. Characters of numeric spans are never
///   changed.
///
/// Returns `None` when nothing deliverable remains.
pub fn compose_segment(text: &str, after_previous: bool) -> Option<String> {
    let body = text.trim_matches(|c: char| c.is_whitespace() || c == ZWNJ);
    if body.is_empty() {
        return None;
    }
    let mut body = body.to_string();
    if !ends_sentence(&body) {
        let spans = find_numeric_spans(&body);
        if let Some((idx, last)) = body.char_indices().next_back() {
            let end = idx + last.len_utf8();
            if SOFT_END.contains(&last) && !is_inside_numeric_span(&spans, idx, end) {
                body.truncate(idx);
                body = body
                    .trim_end_matches(|c: char| c.is_whitespace() || c == ZWNJ)
                    .to_string();
            }
        }
        if body.is_empty() {
            return None;
        }
        body.push('.');
    }
    if !after_previous {
        return Some(body);
    }
    let starts_numeric = find_numeric_spans(&body)
        .first()
        .is_some_and(|span| span.start == 0);
    let first = body.chars().next().unwrap_or(' ');
    if starts_numeric || !NO_SPACE_BEFORE.contains(&first) {
        body.insert(0, ' ');
    }
    Some(body)
}

/// True for a whitespace-only pseudo-word, such as the `"\n"`/`"\n\n"`
/// paragraph breaks the tinypar model inserts in its whole-session
/// `Replaced` rewrite at Stop. They are layout, not dictated words: they
/// are never typed and never counted against already-delivered words.
pub fn is_layout_break(word: &Word) -> bool {
    word.text.chars().all(char::is_whitespace)
}

/// Fold one commit report into the session's aggregate report.
pub fn merge_report(total: &mut Option<CommitReport>, report: CommitReport) {
    match total {
        None => *total = Some(report),
        Some(agg) => {
            agg.planned_units += report.planned_units;
            agg.delivered_units += report.delivered_units;
            agg.delivered_text.push_str(&report.delivered_text);
            agg.recovered_text.push_str(&report.recovered_text);
            for delivery in report.tried {
                if !agg.tried.contains(&delivery) {
                    agg.tried.push(delivery);
                }
            }
            if agg.failure.is_none() {
                agg.failure = report.failure;
            }
            if report.clipboard_restore.is_some() {
                agg.clipboard_restore = report.clipboard_restore;
            }
            if agg.clipboard_restore_error.is_none() {
                agg.clipboard_restore_error = report.clipboard_restore_error;
            }
        }
    }
}

/// Live-delivery state of one dictation episode.
#[derive(Debug, Clone, Default)]
pub struct LiveDelivery {
    /// Committed words already handed to delivery, counted from the start
    /// of the episode (including words the bounded transcript dropped).
    consumed: usize,
    /// The last consumed word, to detect a rewrite of consumed words.
    last_consumed: Option<Word>,
    /// Utterance-boundary signals already acted on.
    boundaries_seen: usize,
    /// Segments delivered or parked so far.
    segments: usize,
    /// Rewrites (`Replaced`) that touched already-delivered words.
    rewrites: usize,
    /// Committed words lost to truncation before they were delivered.
    lost_words: usize,
    /// Sticky failure: once a delivery fails, later segments are parked
    /// for recovery instead of being typed.
    failed: Option<RefuseReason>,
    /// Everything delivered or parked this episode, in order (UI result).
    text: String,
    /// Aggregate of every commit report this episode.
    report: Option<CommitReport>,
}

impl LiveDelivery {
    /// Fresh state for a new episode.
    pub fn new() -> Self {
        Self::default()
    }

    /// Words to deliver now, if a segment is ready.
    ///
    /// `committed` and `truncated` come from one transcript snapshot;
    /// `provisional_empty` says no sentence is open; `boundaries` is the
    /// session's utterance-boundary counter. A segment is ready when the
    /// pending committed words contain a sentence end (it runs through the
    /// last one), or when a new boundary arrived while no sentence is open
    /// (it takes every pending word). `flush` (Stop) takes every pending
    /// word unconditionally.
    pub fn take_ready(
        &mut self,
        committed: &[Word],
        truncated: usize,
        provisional_empty: bool,
        boundaries: usize,
        flush: bool,
    ) -> Vec<Word> {
        // Paragraph breaks (tinypar) would shift word offsets and be
        // mistaken for new words; drop them before any counting.
        let filtered: Vec<Word>;
        let committed: &[Word] = if committed.iter().any(is_layout_break) {
            filtered = committed
                .iter()
                .filter(|w| !is_layout_break(w))
                .cloned()
                .collect();
            &filtered
        } else {
            committed
        };

        let new_boundary = boundaries > self.boundaries_seen;
        // A boundary that arrives while a sentence is still open stays
        // pending until nothing is open: the recognizer may commit the
        // sentence after the boundary signal (TinyASR finalizes after
        // 1.6 s of silence; the session fallback can fire earlier).
        if provisional_empty || flush {
            self.boundaries_seen = self.boundaries_seen.max(boundaries);
        }

        if self.consumed < truncated {
            // Words were dropped by the bounded transcript before they could
            // be delivered. Count them; they cannot be recovered here.
            self.lost_words += truncated - self.consumed;
            tracing::warn!(
                lost = truncated - self.consumed,
                "committed words were truncated before live delivery"
            );
            self.consumed = truncated;
            self.last_consumed = None;
        }
        let mut rel = self.consumed - truncated;

        // A whole-session rewrite (`Replaced`) may change words that were
        // already typed. Append-only: never backspace; flag it and treat the
        // same number of leading words as delivered.
        if rel > 0 {
            let anchor = committed.get(rel - 1);
            let rewritten = match (&self.last_consumed, anchor) {
                (Some(last), Some(now)) => last != now,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if rewritten {
                self.rewrites += 1;
                tracing::warn!(
                    delivered_words = rel,
                    committed_words = committed.len(),
                    "recognizer rewrote words that were already typed; left as typed (append-only)"
                );
                if rel > committed.len() {
                    rel = committed.len();
                    self.consumed = truncated + rel;
                }
                self.last_consumed = rel.checked_sub(1).map(|i| committed[i].clone());
            }
        }

        let pending = &committed[rel..];
        if pending.is_empty() {
            return Vec::new();
        }
        let take = if flush || (new_boundary && provisional_empty) {
            pending.len()
        } else {
            match pending.iter().rposition(|w| ends_sentence(&w.text)) {
                Some(i) => i + 1,
                None => 0,
            }
        };
        if take == 0 {
            return Vec::new();
        }
        let words = pending[..take].to_vec();
        self.consumed += take;
        self.last_consumed = words.last().cloned();
        words
    }

    /// True when committed words exist that were not handed to delivery
    /// yet (streaming waits for them before typing the next sentence).
    pub fn has_undelivered(&self, committed: &[Word], truncated: usize) -> bool {
        let total = truncated + committed.iter().filter(|w| !is_layout_break(w)).count();
        total > self.consumed
    }

    /// True when at least one segment was delivered or parked.
    pub fn has_text(&self) -> bool {
        !self.text.is_empty()
    }

    /// Record a composed segment as delivered/parked this episode.
    pub fn record(&mut self, composed: &str) {
        self.segments += 1;
        self.text.push_str(composed);
    }

    /// The sticky failure, if a delivery already failed this episode.
    pub fn failure(&self) -> Option<&RefuseReason> {
        self.failed.as_ref()
    }

    /// Mark delivery as failed for the rest of the episode.
    pub fn fail(&mut self, reason: RefuseReason) {
        if self.failed.is_none() {
            self.failed = Some(reason);
        }
    }

    /// Fold a commit report into the episode aggregate.
    pub fn merge(&mut self, report: CommitReport) {
        merge_report(&mut self.report, report);
    }

    /// Note text parked for recovery without a commit attempt (sticky
    /// failure) in the aggregate report, when one exists.
    pub fn note_parked(&mut self, text: &str) {
        if let Some(report) = self.report.as_mut() {
            report.recovered_text.push_str(text);
        }
    }

    /// Everything delivered or parked this episode.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The aggregate commit report (None if nothing was committed).
    pub fn report(&self) -> Option<&CommitReport> {
        self.report.as_ref()
    }

    /// Segments delivered or parked this episode.
    pub fn segments(&self) -> usize {
        self.segments
    }

    /// Rewrites of already-delivered words that were flagged (not applied).
    pub fn rewrites(&self) -> usize {
        self.rewrites
    }

    /// Committed words lost to transcript truncation before delivery.
    pub fn lost_words(&self) -> usize {
        self.lost_words
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: f32) -> Word {
        Word {
            text: text.into(),
            start,
            end: start + 0.2,
            join: false,
        }
    }

    #[test]
    fn sentence_end_detection() {
        assert!(ends_sentence("done."));
        assert!(ends_sentence("چطور؟"));
        assert!(ends_sentence("done.»"));
        assert!(ends_sentence("wait…"));
        assert!(!ends_sentence("hello"));
        assert!(!ends_sentence("BP:"));
        assert!(!ends_sentence(""));
    }

    #[test]
    fn first_segment_has_no_leading_space_and_gets_a_period() {
        assert_eq!(compose_segment("hello", false).unwrap(), "hello.");
        assert_eq!(compose_segment("  hello.  ", false).unwrap(), "hello.");
        assert_eq!(compose_segment("چطوری؟", false).unwrap(), "چطوری؟");
    }

    #[test]
    fn later_segments_get_exactly_one_separating_space() {
        assert_eq!(compose_segment("next one", true).unwrap(), " next one.");
        assert_eq!(compose_segment("   next one.", true).unwrap(), " next one.");
    }

    #[test]
    fn no_space_before_leading_punctuation() {
        assert_eq!(compose_segment("، ادامه", true).unwrap(), "، ادامه.");
        assert_eq!(compose_segment(") ok.", true).unwrap(), ") ok.");
    }

    #[test]
    fn edge_zwnj_is_trimmed_and_inner_zwnj_kept() {
        let text = "\u{200C}می\u{200C}شود\u{200C}";
        assert_eq!(compose_segment(text, true).unwrap(), " می\u{200C}شود.");
        assert_eq!(compose_segment("\u{200C} \u{200C}", true), None);
    }

    #[test]
    fn soft_trailing_punctuation_becomes_a_period() {
        assert_eq!(
            compose_segment("بیمار خوب است،", false).unwrap(),
            "بیمار خوب است."
        );
        assert_eq!(compose_segment("ok,", false).unwrap(), "ok.");
    }

    #[test]
    fn numeric_spans_are_never_modified() {
        // The period is appended after the number; digits stay as they are.
        assert_eq!(
            compose_segment("BP 120/80 mmHg", false).unwrap(),
            "BP 120/80 mmHg."
        );
        assert_eq!(compose_segment("دوز 0.5", false).unwrap(), "دوز 0.5.");
        // A segment that starts with a number keeps its separating space.
        assert_eq!(compose_segment("5 mg daily", true).unwrap(), " 5 mg daily.");
    }

    #[test]
    fn empty_segment_is_dropped() {
        assert_eq!(compose_segment("   ", false), None);
        assert_eq!(compose_segment("", true), None);
        assert_eq!(compose_segment(",", false), None);
    }

    #[test]
    fn ready_segment_runs_through_the_last_sentence_end() {
        let mut live = LiveDelivery::new();
        let words = vec![w("one", 0.0), w("two.", 0.5), w("three", 1.0)];
        let ready = live.take_ready(&words, 0, false, 0, false);
        assert_eq!(ready, words[..2].to_vec());
        // Nothing new is ready until the open chunk ends a sentence.
        assert!(live.take_ready(&words, 0, false, 0, false).is_empty());
        let mut more = words.clone();
        more.push(w("four.", 1.5));
        assert_eq!(
            live.take_ready(&more, 0, false, 0, false),
            more[2..].to_vec()
        );
        assert!(live.take_ready(&more, 0, false, 0, true).is_empty());
    }

    #[test]
    fn boundary_with_no_open_sentence_flushes_unpunctuated_words() {
        let mut live = LiveDelivery::new();
        let words = vec![w("hello", 0.0)];
        assert!(live.take_ready(&words, 0, false, 0, false).is_empty());
        // A boundary while a sentence is still open is not enough.
        assert!(live.take_ready(&words, 0, false, 1, false).is_empty());
        assert_eq!(live.take_ready(&words, 0, true, 2, false), words);
        // Consumed: no further flush without a new boundary.
        let more = vec![w("hello", 0.0), w("again", 0.5)];
        assert!(live.take_ready(&more, 0, true, 2, false).is_empty());
    }

    #[test]
    fn boundary_during_an_open_sentence_stays_pending() {
        let mut live = LiveDelivery::new();
        // Boundary arrives while the sentence is still provisional.
        assert!(live.take_ready(&[], 0, false, 1, false).is_empty());
        // The recognizer commits the unpunctuated sentence afterwards.
        let words = vec![w("hello", 0.0)];
        assert_eq!(live.take_ready(&words, 0, true, 1, false), words);
    }

    #[test]
    fn paragraph_breaks_are_never_delivered_or_miscounted() {
        let mut live = LiveDelivery::new();
        let first = vec![w("one.", 0.0), w("two.", 0.5)];
        assert_eq!(live.take_ready(&first, 0, true, 0, false).len(), 2);
        // tinypar's Replace at Stop inserts a break before "two." and the
        // last sentence arrives in the same rewrite.
        let mut brk = w("\n", 0.5);
        brk.join = true;
        let replaced = vec![w("one.", 0.0), brk, w("two.", 0.5), w("three.", 1.0)];
        assert_eq!(
            live.take_ready(&replaced, 0, true, 0, true),
            vec![w("three.", 1.0)]
        );
        assert_eq!(live.rewrites(), 0);
        assert!(is_layout_break(&w("\n\n", 0.0)));
        assert!(!is_layout_break(&w("x", 0.0)));
    }

    #[test]
    fn flush_takes_everything_pending_once() {
        let mut live = LiveDelivery::new();
        let words = vec![w("a", 0.0), w("b", 0.3)];
        assert_eq!(live.take_ready(&words, 0, true, 0, true), words);
        assert!(live.take_ready(&words, 0, true, 0, true).is_empty());
    }

    #[test]
    fn truncation_keeps_the_absolute_offset() {
        let mut live = LiveDelivery::new();
        let first = vec![w("a.", 0.0), w("b.", 0.5)];
        assert_eq!(live.take_ready(&first, 0, true, 0, false).len(), 2);
        // The bounded buffer dropped "a."; "c." is new.
        let later = vec![w("b.", 0.5), w("c.", 1.0)];
        assert_eq!(
            live.take_ready(&later, 1, true, 0, false),
            vec![w("c.", 1.0)]
        );
        assert_eq!(live.lost_words(), 0);
    }

    #[test]
    fn replaced_delivered_words_are_flagged_not_redelivered() {
        let mut live = LiveDelivery::new();
        let first = vec![w("helo.", 0.0)];
        assert_eq!(live.take_ready(&first, 0, true, 0, false).len(), 1);
        // Whole-session rewrite: the delivered word changed, plus one more.
        let rewritten = vec![w("Hello.", 0.0), w("Bye.", 1.0)];
        assert_eq!(
            live.take_ready(&rewritten, 0, true, 0, true),
            vec![w("Bye.", 1.0)]
        );
        assert_eq!(live.rewrites(), 1);
    }

    #[test]
    fn failure_is_sticky() {
        let mut live = LiveDelivery::new();
        assert!(live.failure().is_none());
        live.fail(RefuseReason::TargetDestroyed);
        live.fail(RefuseReason::ReadOnlyControl);
        assert_eq!(live.failure(), Some(&RefuseReason::TargetDestroyed));
    }
}
