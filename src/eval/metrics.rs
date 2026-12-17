//! Scoring: everything here is pure and deterministic (no ASR, no I/O), so
//! the metrics are pinned by unit tests on fixed text pairs.
//!
//! Definitions (reported in `docs/real-speech-protocol.md`):
//!
//! * **WER / CER** — word / character edit distance between the
//!   *orthography-normalized* final reference and final hypothesis, divided
//!   by the reference length. Normalization ([`normalize_for_wer`]) is the
//!   same as `scripts/benchmark_asr.py`: NFKC, lowercase, Arabic→Persian
//!   yeh/kaf, no tatweel or zero-width joiners, ASCII digits, punctuation
//!   as spaces except `.`/`/` between digits.
//! * **Medical terms** — whole-word, case-sensitive, longest-first matches
//!   of the lexicon. Expected = the sentence's annotated `terms`;
//!   predicted = lexicon terms found in the final hypothesis. Recall =
//!   matched / expected, precision = matched / predicted (multisets).
//! * **Numbers** — maximal digit runs with an optional decimal part
//!   (`120`, `0.5`, `37.2`; `120/80` is two numbers). A sample is an exact
//!   match when the hypothesis has the same numbers in the same order.
//! * **Doses** — samples tagged `dose`: exact numbers **and** every
//!   expected term (drug, route, frequency) present.
//! * **Negations** — each annotated cue must occur in the final hypothesis
//!   (as many times as annotated). Extra negation cues that the reference
//!   does not have are counted as insertions.
//! * **Hallucinations** — non-speech controls: every output word;
//!   non-medical speech (controls and `general` sentences): every lexicon
//!   term in the output that the reference does not contain.

use std::collections::BTreeMap;

use unicode_normalization::UnicodeNormalization;

/// Negation cues counted for insertions (normalized form is compared).
pub const NEGATION_CUES: &[&str] = &[
    "ندارد",
    "نشد",
    "نشده",
    "نمی‌کند",
    "نمی‌کشد",
    "نمی‌شود",
    "نمی‌دهد",
    "نشود",
    "نیست",
    "نخورد",
    "انکار",
    "قطع",
    "منفی",
    "رد می‌کند",
    "بدون",
    "denies",
    "no",
    "not",
    "negative",
    "without",
];

fn is_extra_punct(c: char) -> bool {
    matches!(
        c,
        '،' | '؛'
            | '؟'
            | '«'
            | '»'
            | '…'
            | '–'
            | '—'
            | '‘'
            | '’'
            | '“'
            | '”'
            | '٪'
            | '۔'
            | '¡'
            | '¿'
    )
}

fn is_punct(c: char) -> bool {
    (c.is_ascii_punctuation() && !matches!(c, '$' | '+' | '<' | '=' | '>' | '^' | '`' | '|' | '~'))
        || is_extra_punct(c)
}

/// Orthographic normalization for WER/CER (see module docs). Meaningful
/// differences — words, digits, decimal points — survive.
pub fn normalize_for_wer(text: &str) -> String {
    let mapped: Vec<char> = text
        .nfkc()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            '\u{064A}' | '\u{0649}' => Some('\u{06CC}'),
            '\u{0643}' => Some('\u{06A9}'),
            '\u{0640}' | '\u{200C}' | '\u{200D}' | '\u{200E}' | '\u{200F}' | '\u{066C}' => None,
            '\u{066B}' => Some('.'),
            '\u{06F0}'..='\u{06F9}' => char::from_digit(c as u32 - 0x06F0, 10),
            '\u{0660}'..='\u{0669}' => char::from_digit(c as u32 - 0x0660, 10),
            other => Some(other),
        })
        .collect();
    let mut out = String::with_capacity(mapped.len());
    for (i, &c) in mapped.iter().enumerate() {
        let between_digits = i > 0
            && i + 1 < mapped.len()
            && mapped[i - 1].is_ascii_digit()
            && mapped[i + 1].is_ascii_digit();
        if (c == '.' || c == '/') && between_digits {
            out.push(c);
        } else if is_punct(c) {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Levenshtein distance between two sequences.
pub fn edit_distance<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(x != y);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Word and character errors of `hyp` against `reference`, after
/// [`normalize_for_wer`]: `(word_errors, ref_words, char_errors, ref_chars)`.
pub fn error_counts(reference: &str, hyp: &str) -> (usize, usize, usize, usize) {
    let r = normalize_for_wer(reference);
    let h = normalize_for_wer(hyp);
    let rw: Vec<&str> = r.split_whitespace().collect();
    let hw: Vec<&str> = h.split_whitespace().collect();
    let rc: Vec<char> = r.chars().collect();
    let hc: Vec<char> = h.chars().collect();
    (
        edit_distance(&rw, &hw),
        rw.len(),
        edit_distance(&rc, &hc),
        rc.len(),
    )
}

/// Number of words in `text` after normalization.
pub fn word_count(text: &str) -> usize {
    normalize_for_wer(text).split_whitespace().count()
}

/// Numbers in `text` (Persian/Arabic digits read as ASCII), in order.
pub fn extract_numbers(text: &str) -> Vec<String> {
    let chars: Vec<char> = text
        .chars()
        .map(|c| match c {
            '\u{06F0}'..='\u{06F9}' => char::from_digit(c as u32 - 0x06F0, 10).unwrap_or(c),
            '\u{0660}'..='\u{0669}' => char::from_digit(c as u32 - 0x0660, 10).unwrap_or(c),
            '\u{066B}' => '.',
            other => other,
        })
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            out.push(chars[start..i].iter().collect());
        } else {
            i += 1;
        }
    }
    out
}

/// Case-sensitive, whole-word medical-term matcher.
#[derive(Debug, Clone)]
pub struct Lexicon {
    /// Terms, longest first (ties alphabetical).
    terms: Vec<String>,
}

impl Lexicon {
    /// Build from a list of terms.
    pub fn new<I: IntoIterator<Item = String>>(terms: I) -> Lexicon {
        let mut terms: Vec<String> = terms.into_iter().filter(|t| !t.is_empty()).collect();
        terms.sort_by(|a, b| {
            b.chars()
                .count()
                .cmp(&a.chars().count())
                .then_with(|| a.cmp(b))
        });
        terms.dedup();
        Lexicon { terms }
    }

    /// The embedded lexicon (`data/eval/medical_terms.txt`).
    pub fn embedded() -> Lexicon {
        Lexicon::new(super::script::parse_lexicon(
            super::script::MEDICAL_TERMS_TXT,
        ))
    }

    /// Whether `term` is in the lexicon.
    pub fn contains(&self, term: &str) -> bool {
        self.terms.iter().any(|t| t == term)
    }

    /// Number of terms.
    pub fn len(&self) -> usize {
        self.terms.len()
    }

    /// Whether the lexicon is empty.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Lexicon terms in `text`, in text order. A character belongs to at
    /// most one match (longest term wins); a match needs a non-alphanumeric
    /// character (or the text edge) on both sides.
    pub fn find(&self, text: &str) -> Vec<String> {
        let mut chars: Vec<Option<char>> = text.chars().map(Some).collect();
        let mut found: Vec<(usize, String)> = Vec::new();
        for term in &self.terms {
            let t: Vec<char> = term.chars().collect();
            if t.is_empty() || t.len() > chars.len() {
                continue;
            }
            let mut i = 0;
            while i + t.len() <= chars.len() {
                let hit = (0..t.len()).all(|k| chars[i + k] == Some(t[k]));
                let before_ok = i == 0 || !matches!(chars[i - 1], Some(c) if c.is_alphanumeric());
                let after_ok = i + t.len() == chars.len()
                    || !matches!(chars[i + t.len()], Some(c) if c.is_alphanumeric());
                if hit && before_ok && after_ok {
                    for slot in &mut chars[i..i + t.len()] {
                        *slot = None;
                    }
                    found.push((i, term.clone()));
                    i += t.len();
                } else {
                    i += 1;
                }
            }
        }
        found.sort();
        found.into_iter().map(|(_, t)| t).collect()
    }
}

fn multiset<'a, I: IntoIterator<Item = &'a String>>(items: I) -> BTreeMap<&'a str, usize> {
    let mut m = BTreeMap::new();
    for i in items {
        *m.entry(i.as_str()).or_insert(0) += 1;
    }
    m
}

/// `sum(min(a[k], b[k]))` over two multisets.
fn overlap(a: &BTreeMap<&str, usize>, b: &BTreeMap<&str, usize>) -> usize {
    a.iter()
        .map(|(k, n)| (*n).min(b.get(k).copied().unwrap_or(0)))
        .sum()
}

/// Occurrences of the normalized `phrase` as a contiguous word sequence in
/// the normalized `text`.
pub fn count_phrase(text: &str, phrase: &str) -> usize {
    let t = normalize_for_wer(text);
    let p = normalize_for_wer(phrase);
    let tw: Vec<&str> = t.split_whitespace().collect();
    let pw: Vec<&str> = p.split_whitespace().collect();
    if pw.is_empty() || pw.len() > tw.len() {
        return 0;
    }
    tw.windows(pw.len()).filter(|w| *w == pw.as_slice()).count()
}

/// What a sample is, for scoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SampleKind {
    /// A medical script sentence.
    Sentence,
    /// A `general` (non-medical) script sentence.
    GeneralSentence,
    /// A non-speech control (silence, noise, cough/keyboard).
    NonSpeechControl,
    /// The non-medical speech control.
    NonmedicalControl,
}

/// Scoring inputs for one sample. `reference` is the verbatim script text;
/// `expected_terms` / `negations` come from the script annotations.
#[derive(Debug, Clone)]
pub struct ScoreInput<'a> {
    /// Sample kind.
    pub kind: SampleKind,
    /// Verbatim reference (empty for non-speech controls).
    pub reference: &'a str,
    /// Final text the pipeline produces from the reference itself.
    pub reference_final: &'a str,
    /// Raw recognizer output (before the text pipeline).
    pub hyp_raw: &'a str,
    /// Final hypothesis (recognizer + text pipeline).
    pub hyp_final: &'a str,
    /// Annotated style-guide terms.
    pub expected_terms: &'a [String],
    /// Annotated negation cues.
    pub negations: &'a [String],
    /// Whether the sentence is tagged `dose`.
    pub is_dose: bool,
}

/// Per-sample scores (counts only; never text).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SampleScore {
    /// Word errors, final hypothesis vs final reference.
    pub word_errors: usize,
    /// Reference words (final reference, normalized).
    pub ref_words: usize,
    /// Character errors, final hypothesis vs final reference.
    pub char_errors: usize,
    /// Reference characters (normalized).
    pub ref_chars: usize,
    /// Word errors, raw recognizer output vs verbatim reference.
    pub raw_word_errors: usize,
    /// Verbatim reference words.
    pub raw_ref_words: usize,
    /// Expected medical terms.
    pub terms_expected: usize,
    /// Lexicon terms found in the final hypothesis.
    pub terms_predicted: usize,
    /// Expected terms found (multiset overlap).
    pub terms_matched: usize,
    /// Expected terms the pipeline writes from the perfect transcript
    /// (the ceiling the recognizer cannot exceed).
    pub terms_oracle_matched: usize,
    /// Numbers in the reference.
    pub numbers_expected: usize,
    /// Reference numbers found in the hypothesis (multiset overlap).
    pub numbers_matched: usize,
    /// Same numbers in the same order (only meaningful when
    /// `numbers_expected > 0`).
    pub numbers_exact: bool,
    /// Dose sample scored (tagged `dose`).
    pub dose_scored: bool,
    /// Dose sample fully correct (numbers exact + all expected terms).
    pub dose_exact: bool,
    /// Annotated negation cues.
    pub negations_expected: usize,
    /// Annotated cues kept in the final hypothesis.
    pub negations_preserved: usize,
    /// Negation cues in the hypothesis beyond those in the reference.
    pub negation_insertions: usize,
    /// Hallucinated words (non-speech controls: every output word).
    pub hallucinated_words: usize,
    /// Hallucinated medical terms (non-medical speech: lexicon terms the
    /// reference does not contain).
    pub hallucinated_terms: usize,
}

/// Score one sample.
pub fn score(input: &ScoreInput<'_>, lexicon: &Lexicon) -> SampleScore {
    let mut s = SampleScore::default();

    if input.kind == SampleKind::NonSpeechControl {
        // No reference: anything recognized is a hallucination.
        s.hallucinated_words = word_count(input.hyp_final).max(word_count(input.hyp_raw));
        s.word_errors = word_count(input.hyp_final);
        s.terms_predicted = lexicon.find(input.hyp_final).len();
        return s;
    }

    let (we, rw, ce, rc) = error_counts(input.reference_final, input.hyp_final);
    s.word_errors = we;
    s.ref_words = rw;
    s.char_errors = ce;
    s.ref_chars = rc;
    let (raw_we, raw_rw, _, _) = error_counts(input.reference, input.hyp_raw);
    s.raw_word_errors = raw_we;
    s.raw_ref_words = raw_rw;

    let predicted = lexicon.find(input.hyp_final);
    let oracle = lexicon.find(input.reference_final);
    let expected = multiset(input.expected_terms.iter());
    let pred_m = multiset(predicted.iter());
    s.terms_expected = input.expected_terms.len();
    s.terms_predicted = predicted.len();
    s.terms_matched = overlap(&expected, &pred_m);
    s.terms_oracle_matched = overlap(&expected, &multiset(oracle.iter()));

    let ref_numbers = extract_numbers(input.reference);
    let hyp_numbers = extract_numbers(input.hyp_final);
    s.numbers_expected = ref_numbers.len();
    s.numbers_matched = overlap(&multiset(ref_numbers.iter()), &multiset(hyp_numbers.iter()));
    s.numbers_exact = ref_numbers == hyp_numbers;

    if input.is_dose {
        s.dose_scored = true;
        s.dose_exact = s.numbers_exact && s.terms_matched == s.terms_expected;
    }

    s.negations_expected = input.negations.len();
    let mut needed: BTreeMap<&str, usize> = BTreeMap::new();
    for cue in input.negations {
        *needed.entry(cue.as_str()).or_insert(0) += 1;
    }
    s.negations_preserved = needed
        .iter()
        .map(|(cue, n)| (*n).min(count_phrase(input.hyp_final, cue)))
        .sum();
    s.negation_insertions = NEGATION_CUES
        .iter()
        .map(|cue| {
            count_phrase(input.hyp_final, cue)
                .saturating_sub(count_phrase(input.reference_final, cue))
        })
        .sum();

    if matches!(
        input.kind,
        SampleKind::GeneralSentence | SampleKind::NonmedicalControl
    ) {
        let allowed = multiset(oracle.iter());
        s.hallucinated_terms = pred_m
            .iter()
            .map(|(k, n)| n.saturating_sub(allowed.get(k).copied().unwrap_or(0)))
            .sum();
    }
    s
}

/// Percentile (nearest-rank) of `values`; `None` when empty.
pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = ((p / 100.0) * v.len() as f64).ceil().max(1.0) as usize;
    Some(v[rank.min(v.len()) - 1])
}

/// `num / den`, `None` when `den == 0`.
pub fn ratio(num: usize, den: usize) -> Option<f64> {
    (den > 0).then(|| num as f64 / den as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_basics() {
        assert_eq!(edit_distance::<char>(&[], &[]), 0);
        assert_eq!(edit_distance(&['a', 'b', 'c'], &['a', 'c']), 1);
        assert_eq!(edit_distance(&["x", "y"], &["y", "x"]), 2);
    }

    #[test]
    fn percentile_nearest_rank() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(percentile(&v, 50.0), Some(5.0));
        assert_eq!(percentile(&v, 95.0), Some(10.0));
        assert_eq!(percentile(&[], 50.0), None);
    }
}
