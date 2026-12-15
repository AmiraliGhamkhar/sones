//! Deterministic longest-match text rewriter.
//!
//! Ported from the reference implementation
//! (<https://github.com/AmiraliGhamkhar/deepgram-fa-speech> @ `95c36d6c`,
//! `medical_stt/processing/fst.py`), replacing pyahocorasick with a
//! hand-rolled left-to-right longest-match scanner (the crate set is
//! vendored and pinned; the automaton dependency is not needed at our rule
//! scale).
//!
//! Guarantees (covered by `tests/processing_fst.rs`):
//! * Left-to-right processing: matches are applied in the order they start.
//! * Longest valid source match at each position.
//! * Deterministic under rule-order permutation.
//! * Rule conflicts (same source, different targets) resolve to the
//!   lexicographically smallest target and are reported in `conflicts`.
//! * Word-boundary mode treats ZWNJ/ZWJ as word characters: a ZWNJ-joined
//!   Persian compound is ONE word ("میلی\u{200c}جیوه" is not "میلی" next to
//!   "جیوه").
//! * `numeric_ranges` block matches unless the rule opted into digits AND
//!   every overlapping numeric span is wholly inside the match.

/// One rewriting rule (reference `fst.Rule`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Source phrase to match (normalized; see [`super::terminology`]).
    pub source: String,
    /// Replacement text.
    pub target: String,
    /// Opt-in for rules whose source legitimately contains digits.
    pub numeric_in_source: bool,
}

impl Rule {
    /// Rule without a digit allowance.
    pub fn new(source: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            numeric_in_source: false,
        }
    }

    /// Marks the rule as an explicitly reviewed digit-preserving rule.
    pub fn with_digits(mut self) -> Self {
        self.numeric_in_source = true;
        self
    }
}

/// Result of [`DeterministicFST::load`] (reference `fst.LoadResult`).
#[derive(Debug, Default, Clone)]
pub struct LoadResult {
    /// Distinct sources loaded.
    pub rules_loaded: usize,
    /// Conflicts: (source, sorted distinct targets, chosen target).
    pub conflicts: Vec<(String, Vec<String>, String)>,
    /// Rules dropped because their source was empty.
    pub empty_sources_skipped: usize,
}

/// Longest-match, left-to-right deterministic text rewriter.
#[derive(Debug, Default, Clone)]
pub struct DeterministicFST {
    rules: Vec<Rule>,
    numeric_sources: Vec<String>,
    ready: bool,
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
        let mut by_source: Vec<(String, Vec<String>)> = Vec::new();
        let mut numeric_allowed: Vec<(String, bool)> = Vec::new();
        let mut empty_sources_skipped = 0;
        for rule in rules {
            if rule.source.is_empty() {
                empty_sources_skipped += 1;
                continue;
            }
            match by_source.iter_mut().find(|(s, _)| *s == rule.source) {
                Some((_, targets)) => targets.push(rule.target),
                None => by_source.push((rule.source.clone(), vec![rule.target.clone()])),
            }
            // Duplicate sources cannot elevate each other's numeric permission.
            match numeric_allowed.iter_mut().find(|(s, _)| *s == rule.source) {
                Some((_, allowed)) => *allowed = *allowed && rule.numeric_in_source,
                None => numeric_allowed.push((rule.source.clone(), rule.numeric_in_source)),
            }
        }

        let mut conflicts = Vec::new();
        let mut chosen_rules: Vec<Rule> = Vec::new();
        for (source, targets) in &by_source {
            let mut unique: Vec<String> = targets.clone();
            unique.sort();
            unique.dedup();
            let chosen = unique[0].clone();
            if unique.len() > 1 {
                conflicts.push((source.clone(), unique, chosen.clone()));
            }
            chosen_rules.push(Rule {
                source: source.clone(),
                target: chosen,
                numeric_in_source: false,
            });
        }

        self.numeric_sources = numeric_allowed
            .into_iter()
            .filter(|(_, allowed)| *allowed)
            .map(|(source, _)| source)
            .collect();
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

    /// Rewrites `text` using longest-match rules, left to right.
    ///
    /// `protected_ranges` (e.g. negation markers) are never touched.
    /// `numeric_ranges` also block matches, except when a rule explicitly
    /// opts in (`numeric_in_source`) and each overlapping numeric span lies
    /// wholly inside that rule's match.
    ///
    /// `require_word_boundaries` drops matches glued to a word character on
    /// either side. Terminology rewriting turns it on; the plain substring
    /// semantics are pinned by `tests/processing_fst.rs`.
    ///
    /// Filtering happens after overlap resolution rather than before, which
    /// is equivalent here: if a match is rejected because a word character
    /// touches its start, every shorter match at that same start is rejected
    /// for the same reason, and if it is rejected because of its end, the
    /// shorter match ends inside the same run of word characters.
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

        let mut matches = self.longest_matches(text);

        if !protected_ranges.is_empty() {
            let merged = merge_ranges(protected_ranges);
            matches.retain(|m| !overlaps_any(&merged, m.0, m.1));
        }
        if !numeric_ranges.is_empty() {
            let merged = merge_ranges(numeric_ranges);
            matches.retain(|m| {
                let flagged = self.numeric_sources.iter().any(|s| s == &text[m.0..m.1]);
                let mut blocked = false;
                for span in &merged {
                    if span.1 <= m.0 {
                        continue;
                    }
                    if span.0 >= m.1 {
                        break;
                    }
                    // Overlapping numeric span: allowed only when the rule is
                    // flagged and the span is wholly inside the match.
                    if !flagged || span.0 < m.0 || span.1 > m.1 {
                        blocked = true;
                        break;
                    }
                }
                !blocked
            });
        }
        if require_word_boundaries {
            matches.retain(|m| is_whole_word(text, m.0, m.1));
        }

        if gloss {
            render_glossed(text, &matches)
        } else {
            render(text, &matches)
        }
    }

    /// Non-overlapping `(start, end, target)` triples: leftmost-longest at
    /// each scan position. Equivalent to the reference's `iter_long` output
    /// re-resolved by `(start, -len)` with a cursor (see module docs).
    fn longest_matches(&self, text: &str) -> Vec<(usize, usize, String)> {
        let mut out = Vec::new();
        let mut cursor = 0;
        while cursor < text.len() {
            let mut best: Option<(usize, usize, String)> = None;
            for rule in &self.rules {
                let end = cursor + rule.source.len();
                if end > text.len() || !text.is_char_boundary(end) {
                    continue;
                }
                if text[cursor..end] == rule.source[..] {
                    match &best {
                        Some((_, best_end, _)) if *best_end >= end => {}
                        _ => best = Some((cursor, end, rule.target.clone())),
                    }
                }
            }
            match best {
                Some((start, end, target)) => {
                    out.push((start, end, target));
                    cursor = end;
                }
                None => cursor = next_char_boundary(text, cursor),
            }
        }
        out
    }
}

/// Characters that continue a word beyond what `is_alphanumeric()` covers
/// (reference `_WORD_JOINERS`): ZWNJ and ZWJ.
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '\u{200c}' || ch == '\u{200d}'
}

/// True if `text[start..end]` is a complete word, not a fragment of one.
fn is_whole_word(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

fn next_char_boundary(text: &str, mut i: usize) -> usize {
    i += 1;
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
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
/// source contains Persian letters and the target is a Latin term (has a
/// Latin letter and no Arabic-script letter).
pub fn is_gloss_pair(source: &str, target: &str) -> bool {
    source.chars().any(is_arabic_letter)
        && target.chars().any(|c| c.is_ascii_alphabetic())
        && !target.chars().any(is_arabic_letter)
}

/// Bilingual rendering: Persian→Latin matches keep the source and add the
/// target in parentheses. A target that already follows in parentheses
/// (`«آسپرین (aspirin)»` dictated or processed twice) is not repeated.
fn render_glossed(text: &str, matches: &[(usize, usize, String)]) -> String {
    let mut out = String::with_capacity(text.len() + matches.len() * 12);
    let mut cursor = 0;
    for (start, end, target) in matches {
        out.push_str(&text[cursor..*start]);
        let source = &text[*start..*end];
        if is_gloss_pair(source, target) {
            out.push_str(source);
            let already = text[*end..]
                .trim_start_matches(' ')
                .strip_prefix('(')
                .is_some_and(|rest| rest.starts_with(target.as_str()));
            if !already {
                out.push_str(" (");
                out.push_str(target);
                out.push(')');
            }
        } else {
            out.push_str(target);
        }
        cursor = *end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn render(text: &str, matches: &[(usize, usize, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, target) in matches {
        out.push_str(&text[cursor..*start]);
        out.push_str(target);
        cursor = *end;
    }
    out.push_str(&text[cursor..]);
    out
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
    fn substring_semantics_without_boundaries() {
        let f = fst(&[("pre", "PRE-"), ("fix", "-FIX")]);
        assert_eq!(f.apply("prefix", &[], false, &[]), "PRE--FIX");
    }
}
