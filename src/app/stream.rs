//! Streaming (word-by-word) delivery bookkeeping (`injection.mode =
//! "streaming"`).
//!
//! In streaming mode the words of the *open* sentence are typed into the
//! field while the user is still speaking, as soon as the recognizer has
//! kept them unchanged for `injection.stream_stable_ms`. When the sentence
//! is committed, the medical pipeline runs on the final words and the
//! application corrects only the part of the field that differs from what
//! was already typed: [`plan_correction`] gives the number of Backspaces
//! over the changed tail and the text to type after them.
//!
//! This module holds only the pure decisions (no platform, no threads), so
//! they are unit-tested everywhere. Times are monotonic milliseconds.
//!
//! Logging policy: transcript text is never logged; only counts.

use crate::asr::Word;
use crate::injection::FocusTarget;

/// Stability tracking and typed-text record for the open sentence.
#[derive(Debug, Clone, Default)]
pub struct StreamState {
    /// The last hypothesis seen: (text, join) per word.
    hyp: Vec<(String, bool)>,
    /// When each hypothesis word last changed (it or any word before it).
    since: Vec<u64>,
    /// Hypothesis words already typed (a prefix of `hyp` while not diverged).
    typed_words: usize,
    /// The words typed, as (text, join), to detect a rewrite of them.
    typed_hyp: Vec<(String, bool)>,
    /// Exact text typed into the field for the open sentence, including a
    /// leading separator space when one was typed.
    typed: String,
    /// The recognizer rewrote words that were already typed; stop typing
    /// until the sentence is committed and corrected.
    diverged: bool,
    /// The field the open sentence is being typed into.
    target: Option<FocusTarget>,
}

impl StreamState {
    /// Fresh state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed the current provisional hypothesis observed at `now_ms`.
    pub fn observe(&mut self, words: &[Word], now_ms: u64) {
        let new: Vec<(String, bool)> = words
            .iter()
            .filter(|w| !super::live::is_layout_break(w))
            .map(|w| (w.text.clone(), w.join))
            .collect();
        let mut since = Vec::with_capacity(new.len());
        let mut changed = false;
        for (i, word) in new.iter().enumerate() {
            if !changed && self.hyp.get(i) == Some(word) {
                since.push(self.since[i]);
            } else {
                changed = true;
                since.push(now_ms);
            }
        }
        if self.typed_words > 0 {
            let still_prefix =
                new.len() >= self.typed_words && new[..self.typed_words] == self.typed_hyp[..];
            if !still_prefix {
                self.diverged = true;
            }
        }
        self.hyp = new;
        self.since = since;
    }

    /// Number of leading hypothesis words that are stable at `now_ms`: each
    /// unchanged for `stable_ms`, not continued by a joined sub-word, and,
    /// for the newest word, unchanged for twice as long (it may still grow).
    pub fn stable_words(&self, now_ms: u64, stable_ms: u64) -> usize {
        let mut count = 0;
        for i in 0..self.hyp.len() {
            let last = i + 1 == self.hyp.len();
            let needed = if last { stable_ms * 2 } else { stable_ms };
            if now_ms.saturating_sub(self.since[i]) < needed {
                break;
            }
            if self.hyp.get(i + 1).is_some_and(|(_, join)| *join) {
                // The word continues in the next token: not complete yet,
                // but the joined token after it may complete it.
                continue;
            }
            count = i + 1;
        }
        count
    }

    /// The next chunk to type, if stable words beyond the typed ones exist.
    /// `separator_first`: the first chunk of the sentence starts with one
    /// space (the field already holds earlier dictated text).
    pub fn next_chunk(
        &self,
        now_ms: u64,
        stable_ms: u64,
        separator_first: bool,
    ) -> Option<(usize, String)> {
        if self.diverged {
            return None;
        }
        let ready = self.stable_words(now_ms, stable_ms);
        if ready <= self.typed_words {
            return None;
        }
        let mut chunk = String::new();
        for (i, (text, join)) in self.hyp[self.typed_words..ready].iter().enumerate() {
            let first_of_sentence = self.typed_words + i == 0;
            if first_of_sentence {
                if separator_first {
                    chunk.push(' ');
                }
            } else if !join {
                chunk.push(' ');
            }
            chunk.push_str(text);
        }
        if chunk.trim().is_empty() {
            return None;
        }
        Some((ready, chunk))
    }

    /// Record that `text` (all of a chunk returned by
    /// [`StreamState::next_chunk`] for `words` words, or the delivered
    /// prefix of it) was typed into `target`. A partial delivery stops
    /// streaming for this sentence (`complete = false`).
    pub fn mark_typed(&mut self, words: usize, text: &str, target: &FocusTarget, complete: bool) {
        if self.target.is_none() {
            self.target = Some(target.clone());
        }
        self.typed.push_str(text);
        if complete {
            self.typed_words = words.min(self.hyp.len());
            self.typed_hyp = self.hyp[..self.typed_words].to_vec();
        } else {
            self.diverged = true;
        }
    }

    /// The field this sentence is being typed into, if typing started.
    pub fn target(&self) -> Option<&FocusTarget> {
        self.target.as_ref()
    }

    /// Text typed so far for the open sentence.
    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// True when the recognizer rewrote words already typed.
    pub fn diverged(&self) -> bool {
        self.diverged
    }

    /// End the open sentence: return what was typed and where, and reset
    /// (the stability clock restarts for the next sentence).
    pub fn finish(&mut self) -> Option<(String, FocusTarget)> {
        let typed = std::mem::take(&mut self.typed);
        let target = self.target.take();
        *self = Self::default();
        match target {
            Some(target) if !typed.is_empty() => Some((typed, target)),
            _ => None,
        }
    }
}

/// How to turn the `typed` text into `final_text` in the field: the number
/// of Backspaces over the differing tail (one per character) and the text
/// to type after them. The common prefix is kept untouched.
pub fn plan_correction(typed: &str, final_text: &str) -> (usize, String) {
    let mut prefix_bytes = 0;
    let mut prefix_chars = 0;
    for ((ia, a), b) in typed.char_indices().zip(final_text.chars()) {
        if a != b {
            break;
        }
        prefix_bytes = ia + a.len_utf8();
        prefix_chars += 1;
    }
    let backspaces = typed.chars().count() - prefix_chars;
    (backspaces, final_text[prefix_bytes..].to_string())
}

/// The final sentence text in the form that matches what was typed: the
/// leading separator space is kept only when the typed text started with
/// one (the field already held earlier dictated text).
pub fn align_separator(typed: &str, segment: &str) -> String {
    if typed.starts_with(' ') {
        if segment.starts_with(' ') {
            segment.to_string()
        } else {
            format!(" {segment}")
        }
    } else {
        segment.trim_start().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::injection::focus::make_target;

    fn w(text: &str) -> Word {
        Word {
            text: text.into(),
            start: 0.0,
            end: 0.1,
            join: false,
        }
    }

    fn target() -> FocusTarget {
        make_target(1, 2, 3, "Edit", 0)
    }

    #[test]
    fn words_become_ready_only_after_they_stay_unchanged() {
        let mut s = StreamState::new();
        s.observe(&[w("بیمار"), w("آسپ")], 0);
        assert!(s.next_chunk(300, 600, false).is_none());
        // The newest word changed; the first one did not.
        s.observe(&[w("بیمار"), w("آسپرین")], 400);
        let (n, chunk) = s.next_chunk(700, 600, false).unwrap();
        assert_eq!((n, chunk.as_str()), (1, "بیمار"));
        s.mark_typed(n, &chunk, &target(), true);
        // The newest word needs twice the stable time.
        assert!(s.next_chunk(1300, 600, false).is_none());
        let (n, chunk) = s.next_chunk(1600, 600, false).unwrap();
        assert_eq!((n, chunk.as_str()), (2, " آسپرین"));
        s.mark_typed(n, &chunk, &target(), true);
        assert_eq!(s.typed(), "بیمار آسپرین");
    }

    #[test]
    fn separator_is_added_before_the_first_word_when_asked() {
        let mut s = StreamState::new();
        s.observe(&[w("ok"), w("next")], 0);
        let (_, chunk) = s.next_chunk(1000, 600, true).unwrap();
        assert_eq!(chunk, " ok");
    }

    #[test]
    fn a_rewrite_of_typed_words_stops_streaming() {
        let mut s = StreamState::new();
        s.observe(&[w("فشار"), w("خون")], 0);
        let (n, chunk) = s.next_chunk(700, 600, false).unwrap();
        s.mark_typed(n, &chunk, &target(), true);
        s.observe(&[w("فشارخون"), w("بالا")], 800);
        assert!(s.diverged());
        assert!(s.next_chunk(5000, 600, false).is_none());
        let (typed, _) = s.finish().unwrap();
        assert_eq!(typed, "فشار");
        assert!(!s.diverged());
    }

    #[test]
    fn joined_subwords_are_not_split() {
        let mut s = StreamState::new();
        let mut tail = w("ها");
        tail.join = true;
        s.observe(&[w("دارو"), tail, w("x")], 0);
        let (n, chunk) = s.next_chunk(700, 600, false).unwrap();
        assert_eq!((n, chunk.as_str()), (2, "داروها"));
    }

    #[test]
    fn correction_keeps_the_common_prefix() {
        assert_eq!(
            plan_correction("بیمار آسپرین", "بیمار آسپرین (aspirin) مصرف کرد."),
            (0, " (aspirin) مصرف کرد.".to_string())
        );
        assert_eq!(
            plan_correction("فشار ۱۲۰", "فشار 120."),
            (3, "120.".to_string())
        );
        assert_eq!(plan_correction("", "x."), (0, "x.".to_string()));
        assert_eq!(plan_correction("abc", "abc"), (0, String::new()));
    }

    #[test]
    fn separator_alignment_follows_what_was_typed() {
        assert_eq!(align_separator(" a", "b."), " b.");
        assert_eq!(align_separator(" a", " b."), " b.");
        assert_eq!(align_separator("a", " b."), "b.");
    }
}
