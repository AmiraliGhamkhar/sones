//! Streaming (word-by-word) delivery bookkeeping (`injection.mode =
//! "streaming"`).
//!
//! In streaming mode text of the *open* sentence is typed into the field
//! while the user is still speaking.
//!
//! * A word becomes a candidate once the recognizer has kept it unchanged
//!   for `injection.stream_stable_ms` (the newest word twice as long, and a
//!   word continued by a joined sub-word is not complete yet).
//! * What is typed is the **processed** text (medical pipeline: numbers,
//!   units, terms, fidelity guard), not the raw words: the pipeline runs on
//!   the stable words and on the whole hypothesis, and only the common
//!   prefix of both, cut back to a word boundary, is safe to type
//!   ([`safe_prefix`]). A term still being spoken therefore waits until the
//!   words after it are known.
//! * Clinical-critical words are never typed while the sentence is open:
//!   streaming stops before the first word that carries a digit (numbers,
//!   doses, units after them) or a negation cue ([`hold_clinical`]); that
//!   word and everything after it are typed once, at the sentence's
//!   commit. So text typed while speaking never contains a number or a
//!   negation, and a correction can never erase one.
//! * When the sentence is committed and its final composed text continues
//!   what was typed, only the missing rest is typed. When it does not (the
//!   recognizer rewrote typed words), [`plan_correction`] keeps the longest
//!   common prefix (cut back to a word start) and either erases the
//!   diverged tail **of text Sones itself typed in this sentence** with
//!   Backspace and types the final rest (`injection.stream_correction =
//!   "replace"`, only when every safety precondition holds, see
//!   [`super::composition`]), or leaves the typed text alone and types the
//!   final words after the common prefix (`"append"`, and the fallback
//!   whenever erasing is not provably safe).
//! * Window safety (Step 2) applies to every chunk: the sentence is bound
//!   to the window + control when its first chunk is typed; that target is
//!   revalidated before each chunk; on a mismatch typing stops
//!   ([`StreamState::stop`]) and the rest of the sentence goes to recovery
//!   at commit. The application ([`super::composition`]) enforces this; this
//!   module holds only the pure decisions (no platform, no threads), so
//!   they are unit-tested everywhere. Times are monotonic milliseconds.
//!
//! Logging policy: transcript text is never logged; only counts.

use crate::asr::Word;
use crate::injection::{FocusTarget, RefuseReason};

/// Stability tracking and typed-text record for the open sentence.
#[derive(Debug, Clone, Default)]
pub struct StreamState {
    /// The last hypothesis seen: (text, join) per word.
    hyp: Vec<(String, bool)>,
    /// When each hypothesis word last changed (it or any word before it).
    since: Vec<u64>,
    /// Exact text typed into the field for the open sentence, including a
    /// leading separator space when one was typed.
    typed: String,
    /// Typing stopped for this sentence (target mismatch or a failed
    /// delivery); the reason goes with the rest of the sentence to recovery.
    stopped: Option<RefuseReason>,
    /// The window + control the open sentence is bound to (set with its
    /// first typed chunk).
    target: Option<FocusTarget>,
    /// (stable raw text, whole raw text) last run through the pipeline, so
    /// an unchanged hypothesis is not processed again every tick.
    last_eval: Option<(String, String)>,
    /// Platform time right after the last chunk of this sentence was typed.
    last_typed_ms: Option<u64>,
    /// Real user input (keyboard or mouse) was seen while this sentence was
    /// being typed: its text may no longer end where Sones' text ends, so
    /// nothing of it may be erased.
    user_input: bool,
}

/// What the sentence's streamed text looks like when it is committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamedSentence {
    /// Text typed while speaking (with its leading separator, if any).
    pub typed: String,
    /// The field it was typed into.
    pub target: FocusTarget,
    /// Why typing stopped early, if it did.
    pub stopped: Option<RefuseReason>,
    /// Platform time right after the last typed chunk.
    pub last_typed_ms: u64,
    /// Real user input was seen while the sentence was being typed.
    pub user_input: bool,
}

/// How the committed sentence is completed in the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppendPlan {
    /// The final text continues what was typed: type this rest (may be
    /// empty).
    Append(String),
    /// The final text does not continue what was typed.
    Diverged(Correction),
}

/// How a diverged streamed sentence can be brought to its final text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correction {
    /// Bytes of the typed text that stay (the common prefix, cut back to
    /// the start of a word).
    pub keep: usize,
    /// The typed text after `keep`: what Backspace would erase.
    pub erase_text: String,
    /// The final text after `keep`: typed after erasing (`replace`).
    pub replace_rest: String,
    /// Typed instead when nothing may be erased (`append`): the final
    /// words after the common prefix, separated from the typed text by
    /// one space.
    pub append_rest: String,
    /// The full final sentence (no leading separator), for recovery.
    pub full: String,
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

    /// Raw text of the stable words and of the whole hypothesis, when
    /// typing may continue and the pair changed since the last call that
    /// returned it (`None` otherwise: nothing new to evaluate).
    pub fn raw_to_evaluate(&mut self, now_ms: u64, stable_ms: u64) -> Option<(String, String)> {
        if self.stopped.is_some() {
            return None;
        }
        let ready = self.stable_words(now_ms, stable_ms);
        if ready == 0 {
            return None;
        }
        let pair = (join(&self.hyp[..ready]), join(&self.hyp));
        if self.last_eval.as_ref() == Some(&pair) {
            return None;
        }
        self.last_eval = Some(pair.clone());
        Some(pair)
    }

    /// The next chunk to type given the processed `safe` text of the open
    /// sentence (see [`safe_prefix`]). `separator_first`: the sentence
    /// starts with one space (the field already holds earlier dictated
    /// text); it is fixed by the first chunk. `None` when nothing new is
    /// safe, typing stopped, or the safe text no longer continues what was
    /// typed (append-only: the commit decides then).
    pub fn next_chunk(&self, safe: &str, separator_first: bool) -> Option<String> {
        if self.stopped.is_some() || safe.trim().is_empty() {
            return None;
        }
        let total = if self.typed.is_empty() {
            if separator_first {
                format!(" {safe}")
            } else {
                safe.to_string()
            }
        } else if self.typed.starts_with(' ') {
            format!(" {safe}")
        } else {
            safe.to_string()
        };
        let rest = total.strip_prefix(self.typed.as_str())?;
        if rest.trim().is_empty() {
            return None;
        }
        Some(rest.to_string())
    }

    /// Record that `text` (a chunk from [`StreamState::next_chunk`], or the
    /// delivered prefix of it) was typed into `target`. The first chunk
    /// binds the sentence to `target`. A partial delivery stops streaming
    /// for this sentence with `failure`.
    pub fn mark_typed(
        &mut self,
        text: &str,
        target: &FocusTarget,
        failure: Option<RefuseReason>,
        now_ms: u64,
    ) {
        if self.target.is_none() && !text.is_empty() {
            self.target = Some(target.clone());
        }
        if !text.is_empty() {
            self.last_typed_ms = Some(now_ms);
        }
        self.typed.push_str(text);
        if let Some(reason) = failure {
            self.stop(reason);
        }
    }

    /// Stop typing this sentence (target changed, delivery failed). The
    /// first reason is kept.
    pub fn stop(&mut self, reason: RefuseReason) {
        if self.stopped.is_none() {
            self.stopped = Some(reason);
        }
    }

    /// Platform time of the last typed chunk of the open sentence (`None`
    /// before its first chunk).
    pub fn last_typed_ms(&self) -> Option<u64> {
        self.last_typed_ms
    }

    /// Record that real user input happened while the open sentence was
    /// being typed (sticky until the sentence ends).
    pub fn note_user_input(&mut self) {
        self.user_input = true;
    }

    /// Whether real user input was seen during the open sentence.
    pub fn user_input(&self) -> bool {
        self.user_input
    }

    /// The window + control this sentence is bound to, once typing started.
    pub fn target(&self) -> Option<&FocusTarget> {
        self.target.as_ref()
    }

    /// Text typed so far for the open sentence.
    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// Why typing stopped for this sentence, if it did.
    pub fn stopped(&self) -> Option<&RefuseReason> {
        self.stopped.as_ref()
    }

    /// End the open sentence: what was typed, where, and whether typing
    /// stopped; then reset for the next sentence. `None` when nothing was
    /// typed (the sentence is delivered the usual way).
    pub fn finish(&mut self) -> Option<StreamedSentence> {
        let typed = std::mem::take(&mut self.typed);
        let target = self.target.take();
        let stopped = self.stopped.take();
        let last_typed_ms = self.last_typed_ms.unwrap_or(0);
        let user_input = self.user_input;
        *self = Self::default();
        match target {
            Some(target) if !typed.is_empty() => Some(StreamedSentence {
                typed,
                target,
                stopped,
                last_typed_ms,
                user_input,
            }),
            _ => None,
        }
    }
}

fn join(words: &[(String, bool)]) -> String {
    let mut out = String::new();
    for (i, (text, joined)) in words.iter().enumerate() {
        if i > 0 && !joined {
            out.push(' ');
        }
        out.push_str(text);
    }
    out
}

/// The part of the processed stable text that is safe to type: the longest
/// common prefix of `stable` (pipeline output for the stable words) and
/// `whole` (pipeline output for the whole hypothesis), cut back to a word
/// boundary that is a boundary in both (the next character is a space, or
/// the text ends there in `stable` and a space follows in `whole`).
/// Trailing spaces are dropped.
pub fn safe_prefix<'a>(stable: &'a str, whole: &str) -> &'a str {
    let mut common = 0;
    for ((i, a), b) in stable.char_indices().zip(whole.chars()) {
        if a != b {
            break;
        }
        common = i + a.len_utf8();
    }
    let boundary = |p: usize| {
        let next_stable = stable[p..].chars().next();
        let next_whole = whole[p..].chars().next();
        let stable_ok = next_stable.is_none_or(|c| c == ' ');
        let whole_ok = next_whole == Some(' ');
        stable_ok && whole_ok
    };
    let mut cut = 0;
    if common > 0 && boundary(common) {
        cut = common;
    } else {
        for (i, ch) in stable[..common].char_indices().rev() {
            if ch == ' ' && boundary(i) {
                cut = i;
                break;
            }
        }
    }
    stable[..cut].trim_end_matches(' ')
}

/// Complete a streamed sentence: `segment` is the committed, processed and
/// composed sentence; `typed` what was already typed. The leading separator
/// follows what was typed ([`align_separator`]).
pub fn plan_append(typed: &str, segment: &str) -> AppendPlan {
    let final_text = align_separator(typed, segment);
    match final_text.strip_prefix(typed) {
        Some(rest) => AppendPlan::Append(rest.to_string()),
        None => AppendPlan::Diverged(plan_correction(typed, &final_text)),
    }
}

/// Plan the correction of `typed` into `final_text` (already aligned with
/// [`align_separator`]; `final_text` does not start with `typed`).
///
/// The kept part is the longest common character prefix, cut back to the
/// start of a word (just after a space, or the very start), so a word the
/// recognizer changed is always retyped whole and never patched inside.
pub fn plan_correction(typed: &str, final_text: &str) -> Correction {
    let mut common = 0;
    for ((i, a), b) in typed.char_indices().zip(final_text.chars()) {
        if a != b {
            break;
        }
        common = i + a.len_utf8();
    }
    let keep = if common == typed.len() {
        common
    } else {
        typed[..common].rfind(' ').map_or(0, |i| i + 1)
    };
    let erase_text = typed[keep..].to_string();
    let replace_rest = final_text[keep..].to_string();
    let words = replace_rest.trim_start();
    let append_rest = if words.is_empty() || typed.is_empty() || typed.ends_with(' ') {
        words.to_string()
    } else {
        format!(" {words}")
    };
    Correction {
        keep,
        erase_text,
        replace_rest,
        append_rest,
        full: final_text.trim_start().to_string(),
    }
}

/// Number of Backspace presses that erase exactly `text` (typed by Sones
/// just before the caret), or `None` when that count is not the same in
/// every supported editor.
///
/// One Backspace removes one UTF-16 code unit in a classic EDIT control and
/// one code point in RichEdit, Chromium/Edge and Word, which agree for
/// every character of the Basic Multilingual Plane that is not a combining
/// or joining mark. Persian letters, digits, punctuation, spaces and the
/// zero-width non-joiner (ZWNJ, U+200C, typed as its own key in Persian
/// layouts) are all one press. Surrogate pairs (emoji), combining marks
/// (Arabic harakat), the zero-width joiner, variation selectors and
/// control characters are not: editors differ in whether they delete them
/// with their base character, so such text is never erased.
pub fn backspace_count(text: &str) -> Option<usize> {
    let mut count = 0;
    for ch in text.chars() {
        let cp = ch as u32;
        let ambiguous = cp > 0xFFFF
            || ch.is_control()
            || matches!(
                cp,
                0x0300..=0x036F
                    | 0x0483..=0x0489
                    | 0x0591..=0x05C7
                    | 0x0610..=0x061A
                    | 0x064B..=0x065F
                    | 0x0670
                    | 0x06D6..=0x06DC
                    | 0x06DF..=0x06E4
                    | 0x06E7..=0x06E8
                    | 0x06EA..=0x06ED
                    | 0x08D3..=0x08FF
                    | 0x200D
                    | 0x2028..=0x202E
                    | 0x2066..=0x2069
                    | 0x20D0..=0x20FF
                    | 0xFE00..=0xFE0F
                    | 0xFE20..=0xFE2F
                    | 0xFEFF
            );
        if ambiguous {
            return None;
        }
        count += 1;
    }
    Some(count)
}

/// True when `text` carries something clinically critical that must never
/// be erased or typed provisionally: a digit (ASCII, Persian or
/// Arabic-Indic; numbers, doses, units after them) or a negation marker or
/// cue ([`crate::processing::negation::contains_negation`]).
pub fn is_clinical(text: &str) -> bool {
    text.chars().any(is_digit) || crate::processing::negation::contains_negation(text)
}

fn is_digit(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '\u{06F0}'..='\u{06F9}' | '\u{0660}'..='\u{0669}')
}

/// Cut the safe streaming text back to before the first word that is
/// clinically critical ([`is_clinical`]): that word and everything after
/// it wait for the sentence's commit. Trailing spaces are dropped.
pub fn hold_clinical(safe: &str) -> &str {
    let mut start = 0;
    for (i, ch) in safe.char_indices() {
        if ch == ' ' {
            start = i + 1;
            continue;
        }
        if is_digit(ch) {
            return safe[..start].trim_end_matches(' ');
        }
    }
    let spans = crate::processing::negation::find_negation_spans(safe);
    if let Some(&(first, _)) = spans.first() {
        let word_start = safe[..first].rfind(' ').map_or(0, |i| i + 1);
        return safe[..word_start].trim_end_matches(' ');
    }
    safe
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
        assert!(s.raw_to_evaluate(300, 600).is_none());
        // The newest word changed; the first one did not.
        s.observe(&[w("بیمار"), w("آسپرین")], 400);
        let (stable, whole) = s.raw_to_evaluate(700, 600).unwrap();
        assert_eq!((stable.as_str(), whole.as_str()), ("بیمار", "بیمار آسپرین"));
        // Unchanged pair: nothing new to evaluate.
        assert!(s.raw_to_evaluate(800, 600).is_none());
        // The newest word needs twice the stable time.
        assert!(s.raw_to_evaluate(1300, 600).is_none());
        let (stable, _) = s.raw_to_evaluate(1600, 600).unwrap();
        assert_eq!(stable, "بیمار آسپرین");
    }

    #[test]
    fn chunks_only_append_and_keep_the_first_separator() {
        let mut s = StreamState::new();
        let chunk = s.next_chunk("بیمار", true).unwrap();
        assert_eq!(chunk, " بیمار");
        s.mark_typed(&chunk, &target(), None, 1);
        let chunk = s.next_chunk("بیمار آسپرین (aspirin)", false).unwrap();
        assert_eq!(chunk, " آسپرین (aspirin)");
        s.mark_typed(&chunk, &target(), None, 1);
        assert_eq!(s.typed(), " بیمار آسپرین (aspirin)");
        // A safe text that no longer continues the typed one types nothing.
        assert!(s.next_chunk("بیماری", false).is_none());
    }

    #[test]
    fn safe_prefix_waits_for_terms_and_numbers_still_being_spoken() {
        // Whole hypothesis completes a term: only text before it is safe.
        assert_eq!(safe_prefix("بیمار فشار", "بیمار BP"), "بیمار");
        // A number still growing (100 -> 120) is held back.
        assert_eq!(safe_prefix("فشار 100", "فشار 120 روی 80"), "فشار");
        // Same output with and without later words: all of it is safe.
        assert_eq!(
            safe_prefix("آسپرین (aspirin)", "آسپرین (aspirin) مصرف"),
            "آسپرین (aspirin)"
        );
        // Stable text that is the whole hypothesis has no boundary yet.
        assert_eq!(safe_prefix("آسپرین", "آسپرین"), "");
        assert_eq!(safe_prefix("", "x"), "");
    }

    #[test]
    fn a_stop_ends_typing_and_keeps_the_reason() {
        let mut s = StreamState::new();
        s.observe(&[w("فشار"), w("خون")], 0);
        let chunk = s.next_chunk("فشار", false).unwrap();
        s.mark_typed(&chunk, &target(), None, 1);
        s.stop(RefuseReason::ElementChanged);
        assert!(s.next_chunk("فشار خون (BP)", false).is_none());
        assert!(s.raw_to_evaluate(10_000, 600).is_none());
        let done = s.finish().unwrap();
        assert_eq!(done.typed, "فشار");
        assert_eq!(done.stopped, Some(RefuseReason::ElementChanged));
        assert!(s.stopped().is_none() && s.typed().is_empty());
    }

    #[test]
    fn joined_subwords_are_not_split() {
        let mut s = StreamState::new();
        let mut tail = w("ها");
        tail.join = true;
        s.observe(&[w("دارو"), tail, w("x")], 0);
        let (stable, whole) = s.raw_to_evaluate(700, 600).unwrap();
        assert_eq!((stable.as_str(), whole.as_str()), ("داروها", "داروها x"));
    }

    #[test]
    fn append_plan_types_only_the_missing_rest() {
        assert_eq!(
            plan_append("بیمار آسپرین (aspirin)", "بیمار آسپرین (aspirin) مصرف کرد."),
            AppendPlan::Append(" مصرف کرد.".to_string())
        );
        assert_eq!(
            plan_append(" a", "a b."),
            AppendPlan::Append(" b.".to_string())
        );
        assert_eq!(plan_append("abc", "abc"), AppendPlan::Append(String::new()));
    }

    #[test]
    fn correction_keeps_the_common_prefix_back_to_a_word_start() {
        // The recognizer rewrote the last typed word: only that word is
        // erased and retyped whole.
        let AppendPlan::Diverged(c) = plan_append(" بیمار آسپرین", "بیمار آسپیرین مصرف کرد.")
        else {
            panic!("expected a divergence");
        };
        assert_eq!(c.keep, " بیمار ".len());
        assert_eq!(c.erase_text, "آسپرین");
        assert_eq!(c.replace_rest, "آسپیرین مصرف کرد.");
        assert_eq!(c.append_rest, " آسپیرین مصرف کرد.");
        assert_eq!(c.full, "بیمار آسپیرین مصرف کرد.");
        // Typed text and final differ in the first word: everything typed
        // is erased; the leading separator stays.
        let c = plan_correction(" foo bar", " fox bar.");
        assert_eq!((c.keep, c.erase_text.as_str()), (1, "foo bar"));
        assert_eq!(c.replace_rest, "fox bar.");
        // No separator at all: start of the field.
        let c = plan_correction("ab", "ac");
        assert_eq!((c.keep, c.erase_text.as_str()), (0, "ab"));
        // The final sentence is shorter than what was typed.
        let c = plan_correction("a b c", "a b.");
        assert_eq!(c.erase_text, "b c");
        assert_eq!(c.replace_rest, "b.");
        // Typed text ending in a space: append needs no extra separator.
        let c = plan_correction("a b ", "a c.");
        assert_eq!(c.append_rest, "c.");
    }

    #[test]
    fn backspace_count_is_one_per_character_and_refuses_ambiguous_text() {
        assert_eq!(backspace_count("آسپرین"), Some(6));
        // ZWNJ is one press in every supported editor.
        assert_eq!(backspace_count("می\u{200c}شود"), Some(6));
        assert_eq!(backspace_count(" (aspirin)"), Some(10));
        assert_eq!(backspace_count(""), Some(0));
        // Combining marks, joiners, emoji and controls are never erased.
        assert_eq!(backspace_count("بِ"), None);
        assert_eq!(backspace_count("a\u{200d}b"), None);
        assert_eq!(backspace_count("ok 👍"), None);
        assert_eq!(backspace_count("a\nb"), None);
    }

    #[test]
    fn clinical_words_are_held_until_the_commit() {
        assert_eq!(hold_clinical("فشار خون 120 روی 80"), "فشار خون");
        assert_eq!(hold_clinical("دمای ۳۷"), "دمای");
        assert_eq!(hold_clinical("120 mg"), "");
        assert_eq!(hold_clinical("dose10mg"), "");
        assert_eq!(hold_clinical("بیمار تب ندارد"), "بیمار تب");
        assert_eq!(hold_clinical("بیمار بدون درد"), "بیمار");
        assert_eq!(hold_clinical("patient denies pain"), "patient");
        assert_eq!(
            hold_clinical("بیمار آسپرین (aspirin)"),
            "بیمار آسپرین (aspirin)"
        );
        assert!(is_clinical("80 mg"));
        assert!(is_clinical("ندارد"));
        assert!(!is_clinical("آسپرین (aspirin)"));
    }

    #[test]
    fn finish_reports_timing_and_user_input() {
        let mut s = StreamState::new();
        assert_eq!(s.last_typed_ms(), None);
        s.mark_typed("a", &target(), None, 40);
        s.mark_typed(" b", &target(), None, 90);
        assert_eq!(s.last_typed_ms(), Some(90));
        s.note_user_input();
        let done = s.finish().unwrap();
        assert_eq!(done.last_typed_ms, 90);
        assert!(done.user_input);
        assert!(!s.user_input(), "a new sentence starts untouched");
    }

    #[test]
    fn separator_alignment_follows_what_was_typed() {
        assert_eq!(align_separator(" a", "b."), " b.");
        assert_eq!(align_separator(" a", " b."), " b.");
        assert_eq!(align_separator("a", " b."), "b.");
    }
}
