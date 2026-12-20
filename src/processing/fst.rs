//! Deterministic, overlap-aware multi-pattern text rewriter.
//!
//! Originally ported from the reference implementation
//! (<https://github.com/AmiraliGhamkhar/deepgram-fa-speech> @ `95c36d6c`,
//! `medical_stt/processing/fst.py`). Step 1 (2026-12) replaced the
//! hand-rolled scanner with an Aho-Corasick automaton and changed the order
//! of operations to **find all → filter → choose**:
//!
//! 1. **Find all.** One automaton over every rule source (and its separator
//!    variants, below) reports *every* candidate match, overlapping ones
//!    included, in a single pass over the text.
//! 2. **Filter.** Candidates that are not whole words, overlap a protected
//!    span (negation markers, caller ranges) or a numeric span, are dropped
//!    *before* any choice is made. The old scanner chose the longest match at
//!    each position first and filtered afterwards, so an invalid candidate
//!    starting inside a word (`ای اف` inside «برای اف بی اس») consumed the
//!    text and hid the valid match behind it.
//! 3. **Choose.** The surviving candidates are taken longest first, then by
//!    rule priority, then leftmost; a candidate overlapping an already
//!    chosen one is discarded. The result is rendered left to right.
//!
//! **Separator canonicalization.** Persian ASR writes the space between the
//! words of a phrase as a space, a ZWNJ (U+200C) or nothing. Matching runs on
//! a canonical copy of the text where every ZWNJ is a space, against sources
//! canonicalized the same way, so `آر آی`, `آر‌آی` match one rule. A
//! no-separator variant (`آرآی`) is also generated when the word before the
//! separator ends in a non-joining letter (`ا آ د ذ ر ز ژ و`): only then is
//! the joined spelling visually the same word. After a joining letter the
//! joined form is a different written word (`ان تی` vs `انتی`) and is matched
//! only if the rule table lists it explicitly. Word-boundary checks always
//! run on the original text, where ZWNJ is a word character: a ZWNJ compound
//! (`میلی‌جیوه`) is still one word.
//!
//! **Ezafe.** A match may be followed by an ezafe marker: kasra `ِ` or hamza
//! `ٔ` after any source; `‌ی` / ` ی` after a source ending in `ه`; a glued `ی`
//! after a source ending in `ا` or `و`. The marker is consumed with the match.
//! A Latin target drops it (English has no ezafe); a Persian target keeps it,
//! written with ZWNJ after a final `ه` (`docs/medical-style-guide.md` §8).
//!
//! Other guarantees (covered by `tests/processing_fst.rs`):
//! * Deterministic under rule-order permutation.
//! * Rule conflicts (same canonical source, different targets) resolve to
//!   the lexicographically smallest target and are reported in `conflicts`.
//! * `numeric_ranges` block matches unless the rule opted into digits AND
//!   every overlapping numeric span is wholly inside the match.

use aho_corasick::{AhoCorasick, MatchKind};

/// One rewriting rule (reference `fst.Rule`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Source phrase to match (normalized; see [`super::terminology`]).
    pub source: String,
    /// Replacement text.
    pub target: String,
    /// Opt-in for rules whose source legitimately contains digits.
    pub numeric_in_source: bool,
    /// Tie-breaker between equally long overlapping candidates (higher
    /// wins). Default 0.
    pub priority: i32,
}

impl Rule {
    /// Rule without a digit allowance.
    pub fn new(source: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            numeric_in_source: false,
            priority: 0,
        }
    }

    /// Marks the rule as an explicitly reviewed digit-preserving rule.
    pub fn with_digits(mut self) -> Self {
        self.numeric_in_source = true;
        self
    }

    /// Sets the overlap tie-break priority.
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
}

/// Result of [`DeterministicFST::load`] (reference `fst.LoadResult`).
#[derive(Debug, Default, Clone)]
pub struct LoadResult {
    /// Distinct (canonical) sources loaded.
    pub rules_loaded: usize,
    /// Conflicts: (source, sorted distinct targets, chosen target).
    pub conflicts: Vec<(String, Vec<String>, String)>,
    /// Rules dropped because their source was empty.
    pub empty_sources_skipped: usize,
}

const ZWNJ: char = '\u{200c}';

/// Letters that do not join to the following letter: a missing separator
/// after them leaves the written word looking the same.
fn is_non_joining(ch: char) -> bool {
    matches!(
        ch,
        'ا' | 'آ' | 'أ' | 'إ' | 'د' | 'ذ' | 'ر' | 'ز' | 'ژ' | 'و' | 'ؤ' | 'ة'
    )
}

fn is_persian_letter(ch: char) -> bool {
    matches!(ch, '\u{0600}'..='\u{06FF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
        && ch.is_alphabetic()
}

/// Canonical form used for matching: every ZWNJ becomes a space.
fn canonical(source: &str) -> String {
    source.replace(ZWNJ, " ")
}

/// Canonical source plus its no-separator variants (see module docs).
/// Bounded: at most 6 optional separators (64 variants) per source.
fn variants(source: &str) -> Vec<String> {
    let canon = canonical(source);
    let chars: Vec<char> = canon.chars().collect();
    // Separator positions eligible for joining.
    let joinable: Vec<usize> = (1..chars.len().saturating_sub(1))
        .filter(|&i| {
            chars[i] == ' ' && is_non_joining(chars[i - 1]) && is_persian_letter(chars[i + 1])
        })
        .take(6)
        .collect();
    let mut out = Vec::with_capacity(1 << joinable.len());
    for mask in 0u32..(1 << joinable.len()) {
        let variant: String = chars
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                joinable
                    .iter()
                    .position(|j| j == i)
                    .is_none_or(|bit| mask & (1 << bit) == 0)
            })
            .map(|(_, c)| *c)
            .collect();
        out.push(variant);
    }
    out
}

/// Every spelling a rule source matches (canonical form plus generated
/// no-separator variants). Exposed for the rule-audit lint.
pub fn source_variants(source: &str) -> Vec<String> {
    variants(source)
}

/// Overlap-aware deterministic text rewriter.
#[derive(Debug, Default, Clone)]
pub struct DeterministicFST {
    automaton: Option<AhoCorasick>,
    /// Pattern id → rule index.
    pattern_rule: Vec<usize>,
    rules: Vec<Rule>,
    ready: bool,
}

/// A candidate match in original-text byte offsets.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    start: usize,
    /// End of the matched source.
    end: usize,
    /// End including a consumed ezafe marker.
    extent: usize,
    rule: usize,
    /// Byte length of the ezafe marker (0 = none).
    ezafe: usize,
}

impl DeterministicFST {
    /// Empty matcher (passes text through).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds the matcher from `rules`. Like the reference, this is
    /// single-use: construct a new instance to reload (the terminology
    /// engine does exactly that, so `apply()` can never use rules the
    /// engine reports it does not have).
    pub fn load(&mut self, rules: Vec<Rule>) -> LoadResult {
        // Group by canonical source (ZWNJ ≡ space).
        let mut by_source: Vec<(String, String, Vec<Rule>)> = Vec::new();
        let mut empty_sources_skipped = 0;
        for rule in rules {
            if rule.source.is_empty() {
                empty_sources_skipped += 1;
                continue;
            }
            let key = canonical(&rule.source);
            match by_source.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, group)) => group.push(rule),
                None => by_source.push((key, rule.source.clone(), vec![rule])),
            }
        }

        let mut conflicts = Vec::new();
        let mut chosen_rules: Vec<Rule> = Vec::new();
        for (_, first_source, group) in &by_source {
            let mut unique: Vec<String> = group.iter().map(|r| r.target.clone()).collect();
            unique.sort();
            unique.dedup();
            let chosen = unique[0].clone();
            if unique.len() > 1 {
                conflicts.push((first_source.clone(), unique, chosen.clone()));
            }
            chosen_rules.push(Rule {
                source: first_source.clone(),
                target: chosen,
                // Duplicate sources cannot elevate each other's permission.
                numeric_in_source: group.iter().all(|r| r.numeric_in_source),
                priority: group.iter().map(|r| r.priority).max().unwrap_or(0),
            });
        }

        // Patterns: every variant of every source; an identical variant from
        // two different rules keeps the first in deterministic source order.
        let mut order: Vec<usize> = (0..chosen_rules.len()).collect();
        order.sort_by(|&a, &b| chosen_rules[a].source.cmp(&chosen_rules[b].source));
        let mut patterns: Vec<String> = Vec::new();
        let mut pattern_rule: Vec<usize> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for idx in order {
            for variant in variants(&chosen_rules[idx].source) {
                if seen.insert(variant.clone()) {
                    patterns.push(variant);
                    pattern_rule.push(idx);
                }
            }
        }
        self.automaton = if patterns.is_empty() {
            None
        } else {
            Some(
                AhoCorasick::builder()
                    .match_kind(MatchKind::Standard)
                    .build(&patterns)
                    .expect("rule automaton builds from literal patterns"),
            )
        };
        self.pattern_rule = pattern_rule;
        self.rules = chosen_rules;
        self.ready = true;
        LoadResult {
            rules_loaded: by_source.len(),
            conflicts,
            empty_sources_skipped,
        }
    }

    /// Number of distinct sources loaded.
    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// True after a successful [`Self::load`].
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// Rewrites `text`: find all candidates, filter, choose (module docs).
    ///
    /// `protected_ranges` (e.g. negation markers) are never touched.
    /// `numeric_ranges` also block matches, except when a rule explicitly
    /// opts in (`numeric_in_source`) and each overlapping numeric span lies
    /// wholly inside that rule's match.
    ///
    /// `require_word_boundaries` drops matches glued to a word character on
    /// either side (ZWNJ counts as a word character). Terminology rewriting
    /// turns it on; the plain substring semantics are pinned by
    /// `tests/processing_fst.rs`.
    pub fn apply(
        &self,
        text: &str,
        protected_ranges: &[(usize, usize)],
        require_word_boundaries: bool,
        numeric_ranges: &[(usize, usize)],
    ) -> String {
        self.apply_styled(
            text,
            protected_ranges,
            require_word_boundaries,
            numeric_ranges,
            false,
        )
    }

    /// Like [`DeterministicFST::apply`]; with `gloss` a match whose source is
    /// Persian (Arabic-script) and whose target is Latin keeps the dictated
    /// source and adds the target after it in parentheses
    /// (`«فشار خون (BP)»`) instead of replacing it. Every other match
    /// (Persian→Persian, Latin→Latin spelling fixes) still replaces.
    pub fn apply_styled(
        &self,
        text: &str,
        protected_ranges: &[(usize, usize)],
        require_word_boundaries: bool,
        numeric_ranges: &[(usize, usize)],
        gloss: bool,
    ) -> String {
        if text.is_empty() || !self.ready || self.rules.is_empty() {
            return text.to_string();
        }
        let chosen = self.choose(
            text,
            protected_ranges,
            require_word_boundaries,
            numeric_ranges,
        );
        self.render(text, &chosen, gloss)
    }

    /// Like [`Self::apply`], but keeps a chosen replacement only if
    /// `accept` approves the text with it applied (replacements are tried
    /// left to right, each on top of the ones already kept). Used by the
    /// fidelity guard to revert exactly the offending replacement instead of
    /// a whole stage.
    pub fn apply_selective(
        &self,
        text: &str,
        protected_ranges: &[(usize, usize)],
        require_word_boundaries: bool,
        numeric_ranges: &[(usize, usize)],
        accept: &dyn Fn(&str) -> bool,
    ) -> (String, usize) {
        self.apply_selective_styled(
            text,
            protected_ranges,
            require_word_boundaries,
            numeric_ranges,
            false,
            accept,
        )
    }

    /// [`Self::apply_selective`] with the term style of
    /// [`Self::apply_styled`] (`gloss`), so the guard judges exactly the
    /// text the pipeline would write.
    pub fn apply_selective_styled(
        &self,
        text: &str,
        protected_ranges: &[(usize, usize)],
        require_word_boundaries: bool,
        numeric_ranges: &[(usize, usize)],
        gloss: bool,
        accept: &dyn Fn(&str) -> bool,
    ) -> (String, usize) {
        if text.is_empty() || !self.ready || self.rules.is_empty() {
            return (text.to_string(), 0);
        }
        let chosen = self.choose(
            text,
            protected_ranges,
            require_word_boundaries,
            numeric_ranges,
        );
        let mut kept: Vec<Candidate> = Vec::with_capacity(chosen.len());
        let mut rejected = 0;
        for c in chosen {
            kept.push(c);
            if !accept(&self.render(text, &kept, gloss)) {
                kept.pop();
                rejected += 1;
            }
        }
        (self.render(text, &kept, gloss), rejected)
    }

    /// Steps 1-3 of the module docs: the non-overlapping winners, by start.
    fn choose(
        &self,
        text: &str,
        protected_ranges: &[(usize, usize)],
        require_word_boundaries: bool,
        numeric_ranges: &[(usize, usize)],
    ) -> Vec<Candidate> {
        let Some(automaton) = &self.automaton else {
            return Vec::new();
        };
        // Canonical text (ZWNJ -> space) with a byte map back to `text`.
        let (canon, to_orig) = canonical_with_map(text);

        let protected = merge_ranges(protected_ranges);
        let numeric = merge_ranges(numeric_ranges);

        // 1) Find all + 2) filter.
        let mut candidates: Vec<Candidate> = Vec::new();
        for m in automaton.find_overlapping_iter(&canon) {
            let rule_idx = self.pattern_rule[m.pattern().as_usize()];
            let start = to_orig[m.start()];
            let end = to_orig[m.end()];
            if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                continue;
            }
            let rule = &self.rules[rule_idx];
            let ezafe = if require_word_boundaries {
                ezafe_len(text, end, &rule.source)
            } else {
                0
            };
            let extent = end + ezafe;
            if require_word_boundaries && !is_whole_word(text, start, extent) {
                continue;
            }
            if overlaps_any(&protected, start, extent) {
                continue;
            }
            if !numeric.is_empty() && numeric_blocked(&numeric, start, end, extent, rule) {
                continue;
            }
            candidates.push(Candidate {
                start,
                end,
                extent,
                rule: rule_idx,
                ezafe,
            });
        }

        // 3) Choose: longest, then priority, then leftmost.
        candidates.sort_by(|a, b| {
            (b.end - b.start)
                .cmp(&(a.end - a.start))
                .then(
                    self.rules[b.rule]
                        .priority
                        .cmp(&self.rules[a.rule].priority),
                )
                .then(a.start.cmp(&b.start))
                .then(a.rule.cmp(&b.rule))
        });
        let mut chosen: Vec<Candidate> = Vec::new();
        let mut occupied = vec![false; text.len()];
        for c in candidates {
            if occupied[c.start..c.extent].iter().all(|o| !o) {
                occupied[c.start..c.extent].fill(true);
                chosen.push(c);
            }
        }
        chosen.sort_by_key(|c| c.start);
        chosen
    }

    /// Render the chosen matches left to right. With `gloss`, a Persian→Latin
    /// match whose pair passes [`is_gloss_pair`] keeps the dictated source
    /// (and its ezafe marker) and adds the target in parentheses
    /// (`«فشار خون (BP)»`); a target already following in parentheses
    /// (text processed twice) is not repeated.
    fn render(&self, text: &str, chosen: &[Candidate], gloss: bool) -> String {
        let mut out = String::with_capacity(text.len() + chosen.len() * 12);
        let mut cursor = 0;
        for c in chosen {
            out.push_str(&text[cursor..c.start]);
            let target = &self.rules[c.rule].target;
            let source = &text[c.start..c.end];
            if gloss && is_gloss_pair(source, target) {
                out.push_str(&text[c.start..c.extent]);
                let already = text[c.extent..]
                    .trim_start_matches(' ')
                    .strip_prefix('(')
                    .is_some_and(|rest| rest.starts_with(target.as_str()));
                if !already {
                    out.push_str(" (");
                    out.push_str(target);
                    out.push(')');
                }
                cursor = c.extent;
                continue;
            }
            out.push_str(target);
            if c.ezafe > 0 && ends_with_persian_letter(target) {
                let marker = &text[c.end..c.extent];
                let yeh = matches!(marker, "ی" | " ی" | "\u{200c}ی");
                if yeh && target.ends_with('ه') {
                    // Style guide §8: «ه» + ezafe is written «ه‌ی».
                    out.push_str("\u{200c}ی");
                } else if yeh && (target.ends_with('ا') || target.ends_with('و')) {
                    out.push('ی');
                } else {
                    out.push_str(marker);
                }
            }
            cursor = c.extent;
        }
        out.push_str(&text[cursor..]);
        out
    }
}

fn ends_with_persian_letter(text: &str) -> bool {
    text.chars().next_back().is_some_and(is_persian_letter)
}

/// Byte length of an ezafe marker right after a match ending at `end` whose
/// rule source is `source` (0 if none). See module docs.
fn ezafe_len(text: &str, end: usize, source: &str) -> usize {
    let rest = &text[end..];
    let last = source.chars().next_back();
    let boundary_after = |len: usize| !rest[len..].chars().next().is_some_and(is_word_char);
    for mark in ['\u{0650}', '\u{0654}'] {
        if rest.starts_with(mark) && boundary_after(mark.len_utf8()) {
            return mark.len_utf8();
        }
    }
    match last {
        Some('ه') => {
            for marker in ["\u{200c}ی", " ی"] {
                if rest.starts_with(marker) && boundary_after(marker.len()) {
                    return marker.len();
                }
            }
            0
        }
        Some('ا' | 'و') if rest.starts_with('ی') && boundary_after('ی'.len_utf8()) => {
            'ی'.len_utf8()
        }
        _ => 0,
    }
}

/// Canonical text (ZWNJ → space) plus `map[i]` = original byte offset of
/// canonical byte `i` (length `canon.len() + 1`).
fn canonical_with_map(text: &str) -> (String, Vec<usize>) {
    let mut canon = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    for (i, ch) in text.char_indices() {
        if ch == ZWNJ {
            canon.push(' ');
            map.push(i);
        } else {
            let len = ch.len_utf8();
            canon.push(ch);
            for k in 0..len {
                map.push(i + k);
            }
        }
    }
    map.push(text.len());
    (canon, map)
}

fn numeric_blocked(
    numeric: &[(usize, usize)],
    start: usize,
    end: usize,
    extent: usize,
    rule: &Rule,
) -> bool {
    for span in numeric {
        if span.1 <= start {
            continue;
        }
        if span.0 >= extent {
            break;
        }
        // Overlapping numeric span: allowed only when the rule is flagged
        // and the span is wholly inside the matched source.
        if !rule.numeric_in_source || span.0 < start || span.1 > end {
            return true;
        }
    }
    false
}

/// Characters that continue a word beyond what `is_alphanumeric()` covers
/// (reference `_WORD_JOINERS`): ZWNJ and ZWJ.
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == ZWNJ || ch == '\u{200d}'
}

/// True if `text[start..end]` is a complete word, not a fragment of one.
fn is_whole_word(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

fn merge_ranges(ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut sorted: Vec<(usize, usize)> = ranges.to_vec();
    sorted.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in sorted {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

fn overlaps_any(merged: &[(usize, usize)], start: usize, end: usize) -> bool {
    merged.iter().any(|(s, e)| *s < end && *e > start)
}

/// True for a letter of the Arabic script (Persian included).
fn is_arabic_letter(ch: char) -> bool {
    ch.is_alphabetic()
        && matches!(ch as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// True when a match should be written as `source (target)`: the dictated
/// source is not a letter-name spelling of the target, contains Persian letters, the target is a Latin term (has a
/// Latin letter and no Arabic-script letter), and writing both keeps the
/// fidelity signature unchanged: neither side carries a number, a dose
/// unit, a digit-bearing identifier or a negation cue. Otherwise the
/// number / negation would appear twice and the fidelity guard would
/// revert the rule, so such a pair is written in replace style (target
/// only), whose fidelity the terminology loader already verified.
pub fn is_gloss_pair(source: &str, target: &str) -> bool {
    use super::fidelity::signature;
    // v0.3.0: a source that only spells the term aloud («سی بی سی», «اس پی
    // او تو», «آی وی لاین») says the same thing as its Latin target; writing
    // both («سی بی سی (CBC)») would type the term twice.
    if super::lexicon::is_spoken_spelling(source) {
        return false;
    }
    if !(source.chars().any(is_arabic_letter)
        && target.chars().any(|c| c.is_ascii_alphabetic())
        && !target.chars().any(is_arabic_letter))
    {
        return false;
    }
    let neutral = |text: &str| {
        let sig = signature(text);
        sig.numbers.is_empty() && sig.identifiers.is_empty() && sig.negations == 0
    };
    if source
        .chars()
        .any(|c| c.is_ascii_digit() || ('\u{06F0}'..='\u{06F9}').contains(&c))
    {
        return false;
    }
    neutral(source)
        && (neutral(target) || {
            // A digit-bearing identifier target (`SpO2`) is fine once: the
            // Persian source carries no number of its own.
            let sig = signature(target);
            sig.numbers.is_empty() && sig.negations == 0
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fst(pairs: &[(&str, &str)]) -> DeterministicFST {
        let mut fst = DeterministicFST::new();
        fst.load(pairs.iter().map(|(s, t)| Rule::new(*s, *t)).collect());
        fst
    }

    #[test]
    fn longest_match_wins_at_a_position() {
        let f = fst(&[("ab", "SHORT"), ("abc", "LONG")]);
        assert_eq!(f.apply("xabcy", &[], false, &[]), "xLONGy");
    }

    #[test]
    fn conflicts_choose_lexicographically_smallest_target() {
        let mut f = DeterministicFST::new();
        let result = f.load(vec![
            Rule::new("term", "zzz"),
            Rule::new("term", "aaa"),
            Rule::new("term", "zzz"),
        ]);
        assert_eq!(result.rules_loaded, 1);
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(f.apply("term!", &[], false, &[]), "aaa!");
    }

    #[test]
    fn gloss_keeps_persian_source_and_adds_latin_target() {
        let f = fst(&[("فشار خون", "BP"), ("آسپرین", "aspirin"), ("EKG", "ECG")]);
        assert_eq!(
            f.apply_styled("فشار خون بالا و آسپرین", &[], true, &[], true),
            "فشار خون (BP) بالا و آسپرین (aspirin)"
        );
        // Latin -> Latin spelling fixes still replace.
        assert_eq!(
            f.apply_styled("EKG نرمال", &[], true, &[], true),
            "ECG نرمال"
        );
        // Without gloss the old replacement behavior is unchanged.
        assert_eq!(f.apply("آسپرین", &[], true, &[]), "aspirin");
        // An existing gloss is not repeated.
        assert_eq!(
            f.apply_styled("آسپرین (aspirin)", &[], true, &[], true),
            "آسپرین (aspirin)"
        );
    }

    #[test]
    fn gloss_falls_back_to_replace_when_it_would_duplicate_numbers_or_negations() {
        // Writing both sides would count the dose / negation twice and the
        // fidelity guard would revert the rule: these pairs replace.
        assert!(!is_gloss_pair("دکستروز 5 درصد در آب", "D5W"));
        assert!(!is_gloss_pair("منفی", "negative"));
        assert!(!is_gloss_pair("پنج میلی گرم", "5 mg"));
        assert!(is_gloss_pair("فشار خون", "BP"));
        assert!(is_gloss_pair("اشباع اکسیژن", "SpO2"));
        let f = fst(&[("دکستروز 5 درصد در آب", "D5W"), ("آسپرین", "aspirin")]);
        assert_eq!(
            f.apply_styled("آسپرین و دکستروز 5 درصد در آب", &[], true, &[], true),
            "آسپرین (aspirin) و D5W"
        );
    }

    #[test]
    fn substring_semantics_without_boundaries() {
        let f = fst(&[("pre", "PRE-"), ("fix", "-FIX")]);
        assert_eq!(f.apply("prefix", &[], false, &[]), "PRE--FIX");
    }

    #[test]
    fn variants_join_only_after_non_joining_letters() {
        assert_eq!(variants("آر آی"), ["آر آی", "آرآی"]);
        assert_eq!(variants("ان تی"), ["ان تی"]);
        assert_eq!(variants("آر\u{200c}آی"), ["آر آی", "آرآی"]);
    }

    #[test]
    fn invalid_candidate_does_not_hide_a_valid_one() {
        // «ای اف» starts inside «برای»; it must be filtered before choosing,
        // so «اف بی اس» (FBS) behind it still matches.
        let f = fst(&[("ای اف", "EF"), ("اف بی اس", "FBS")]);
        assert_eq!(f.apply("برای اف بی اس", &[], true, &[]), "برای FBS");
    }

    #[test]
    fn priority_breaks_equal_length_ties() {
        let mut f = DeterministicFST::new();
        f.load(vec![
            Rule::new("ab", "L"),
            Rule::new("bc", "R").with_priority(1),
        ]);
        assert_eq!(f.apply("abc", &[], false, &[]), "aR");
    }
}
