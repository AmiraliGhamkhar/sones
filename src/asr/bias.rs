//! Decoder-level contextual biasing toward the medical lexicon (v0.3.0).
//!
//! [`LexiconBias`] implements the `tinyasr::Bias` hook (a small, documented
//! patch of the vendored engine: `third_party/tinyasr/PATCHES.md`). It is a
//! character-level **Aho-Corasick** automaton over the lexicon's bias phrases
//! (`data/medical_lexicon.toml`, `bias = [...]`), matched on the text the
//! beam-search hypotheses write, so a phrase is found whatever pieces the
//! tokenizer splits it into and across word boundaries («سی بی سی», «آی وی
//! لاین»).
//!
//! Scoring (icefall/sherpa "hotwords" semantics):
//!
//! * every letter that extends a match earns `weight` nats, capped at
//!   `max_boost` per phrase;
//! * a phrase completed at a word boundary keeps its bonus plus
//!   `completion`;
//! * when a partial match fails, the bonus collected so far is taken back
//!   (the failure link moves to a shorter suffix with a smaller score), so a
//!   prefix that does not become a listed phrase nets zero.
//!
//! Safety:
//!
//! * **Never on silence**: the engine grants a bonus only on frames whose blank
//!   probability is at most `max_blank_prob` and only to tokens whose own
//!   log-probability is at least `min_token_logp`; a token that fails the gate
//!   breaks any open match. Phrases only re-rank what the model already hears.
//! * **No numbers, no negations**: the lexicon refuses bias phrases that carry
//!   a digit, a number word or a negation cue ([`crate::processing::lexicon`]).
//! * **Consensus guard** ([`protected_signature`]): whenever biasing changed a
//!   result, the engine also runs the plain search; the biased words are used
//!   only if numbers (with their units), digit identifiers, number words,
//!   spoken units (each with the number word or digits before it: «بیست میلی
//!   گرم» can never become «بیست میلی اکی والان») and negation cues are
//!   exactly those of the plain result.
//! * **Lexicon-only, near-spelling changes** ([`LexiconBias::changes_are_lexicon_phrases`]):
//!   every changed region must be a listed phrase, and that phrase must be a
//!   near-spelling of what the plain search heard there (at most
//!   [`MAX_EDIT_RATIO`] of its letters edited, v0.3.1). Biasing repairs a
//!   misheard spelling («همو گلوبین», «پی او در»); it never replaces a
//!   well-recognized ordinary word with a lexicon term («فلویید ندارد» stays,
//!   never «فلبیت ندارد»).
//!
//! Greedy decoding (beam 1: streaming partials, `low_cpu` mid-sentence
//! refreshes) is never biased; the full-context passes that commit text are.

use std::collections::BTreeMap;

use crate::processing::fidelity::{Signature, signature};
use crate::processing::lexicon::{Lexicon, number_words, spoken_units};
use crate::processing::negation::count_negation_cues;
use crate::processing::normalize::{NormalizeOptions, normalize_with};

/// Biasing parameters (`[asr.biasing]` in the configuration).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiasParams {
    /// Bonus per matched letter, nats.
    pub weight: f32,
    /// Extra bonus for a completed phrase, nats.
    pub completion: f32,
    /// Cap on the letter bonus of one phrase, nats.
    pub max_boost: f32,
    /// Bias only on frames whose blank probability is at most this.
    pub max_blank_prob: f32,
    /// Bias only tokens whose log-probability is at least this.
    pub min_token_logp: f32,
    /// Run the consensus guard (protected content must not change).
    pub guard: bool,
}

impl Default for BiasParams {
    fn default() -> Self {
        Self {
            weight: 0.8,
            completion: 1.5,
            max_boost: 6.0,
            max_blank_prob: 0.95,
            min_token_logp: -6.0,
            guard: true,
        }
    }
}

const ROOT: u32 = 0;
const SPACE: u32 = 1;

#[derive(Debug, Clone, Default)]
struct Node {
    next: Vec<(char, u32)>,
    fail: u32,
    letters: u16,
    last_space: bool,
    term: bool,
    /// Deepest terminal node on the path from the root to this one (itself
    /// included): a phrase already completed inside a longer match.
    done: Option<u32>,
}

/// The lexicon's bias phrases as a character-level Aho-Corasick automaton.
#[derive(Debug, Clone)]
pub struct LexiconBias {
    nodes: Vec<Node>,
    params: BiasParams,
    phrases: usize,
    /// The folded phrases (single spaces, no edge spaces), for the guard.
    folded: Vec<String>,
}

/// Fold one character of hypothesis or phrase text: case, Arabic/Persian
/// letterforms, diacritics and tatweel removed, ZWNJ and punctuation become
/// a word boundary (space). `None` = drop the character.
fn fold(c: char) -> Option<char> {
    match c {
        '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{0640}' => None,
        '\u{200C}' | '\u{200D}' => Some(' '),
        'ي' | 'ى' => Some('ی'),
        'ك' => Some('ک'),
        'ۀ' | 'ة' => Some('ه'),
        'أ' | 'إ' => Some('ا'),
        c if c.is_alphanumeric() => Some(c.to_lowercase().next().unwrap_or(c)),
        _ => Some(' '),
    }
}

impl LexiconBias {
    /// Build from the lexicon's bias phrases.
    pub fn new(lexicon: &Lexicon, params: BiasParams) -> LexiconBias {
        Self::from_phrases(&lexicon.bias_phrases(), params)
    }

    /// Build from explicit phrases (tests, tools).
    pub fn from_phrases(phrases: &[String], params: BiasParams) -> LexiconBias {
        let mut nodes = vec![Node::default(), Node::default()];
        nodes[ROOT as usize].next.push((' ', SPACE));
        nodes[SPACE as usize].last_space = true;
        let mut count = 0;
        let mut folded_all = Vec::new();
        for p in phrases {
            let mut folded = String::from(" ");
            for c in p.chars().filter_map(fold) {
                if c == ' ' && folded.ends_with(' ') {
                    continue;
                }
                folded.push(c);
            }
            if !folded.ends_with(' ') {
                folded.push(' ');
            }
            if folded.trim().is_empty() {
                continue;
            }
            count += 1;
            folded_all.push(folded.trim().to_string());
            let mut u = ROOT;
            for c in folded.chars() {
                let found = nodes[u as usize]
                    .next
                    .iter()
                    .find(|(k, _)| *k == c)
                    .map(|&(_, v)| v);
                u = match found {
                    Some(v) => v,
                    None => {
                        let parent = &nodes[u as usize];
                        let node = Node {
                            letters: parent.letters + u16::from(c != ' '),
                            last_space: c == ' ',
                            ..Node::default()
                        };
                        nodes.push(node);
                        let v = (nodes.len() - 1) as u32;
                        nodes[u as usize].next.push((c, v));
                        v
                    }
                };
            }
            nodes[u as usize].term = true;
        }
        // completed-phrase ancestors (the trie is a tree: parents first)
        let mut stack = vec![(ROOT, None)];
        while let Some((u, done)) = stack.pop() {
            let done = if nodes[u as usize].term {
                Some(u)
            } else {
                done
            };
            nodes[u as usize].done = done;
            for &(_, v) in &nodes[u as usize].next {
                stack.push((v, done));
            }
        }
        // failure links, breadth first
        let mut queue = std::collections::VecDeque::new();
        for &(_, v) in &nodes[ROOT as usize].next.clone() {
            nodes[v as usize].fail = ROOT;
            queue.push_back(v);
        }
        while let Some(u) = queue.pop_front() {
            for (c, v) in nodes[u as usize].next.clone() {
                let mut f = nodes[u as usize].fail;
                let target = loop {
                    if let Some(&(_, w)) = nodes[f as usize].next.iter().find(|(k, _)| *k == c)
                        && w != v
                    {
                        break w;
                    }
                    if f == ROOT {
                        break ROOT;
                    }
                    f = nodes[f as usize].fail;
                };
                nodes[v as usize].fail = target;
                queue.push_back(v);
            }
        }
        LexiconBias {
            nodes,
            params,
            phrases: count,
            folded: folded_all,
        }
    }

    /// Number of phrases in the automaton.
    pub fn phrase_count(&self) -> usize {
        self.phrases
    }

    /// The parameters.
    pub fn params(&self) -> BiasParams {
        self.params
    }

    fn score(&self, u: u32) -> f32 {
        (f32::from(self.nodes[u as usize].letters) * self.params.weight).min(self.params.max_boost)
    }

    fn goto(&self, u: u32, c: char) -> Option<u32> {
        self.nodes[u as usize]
            .next
            .iter()
            .find(|(k, _)| *k == c)
            .map(|&(_, v)| v)
    }

    /// Feed one folded character: (next state, delta).
    fn feed(&self, mut u: u32, c: char) -> (u32, f32) {
        if c == ' ' && self.nodes[u as usize].last_space {
            return (u, 0.0);
        }
        let mut delta = 0.0;
        loop {
            if let Some(v) = self.goto(u, c) {
                return (v, delta + self.score(v) - self.score(u));
            }
            if let Some(a) = self.nodes[u as usize].done {
                // a completed phrase (here or inside the longer match that just
                // failed): its bonus is kept, plus the completion bonus; the
                // letters matched beyond it are taken back
                delta += self.params.completion + self.score(a) - self.score(u);
                u = SPACE;
                if c == ' ' {
                    return (u, delta);
                }
                continue;
            }
            if u == ROOT {
                return (ROOT, delta);
            }
            let f = self.nodes[u as usize].fail;
            delta += self.score(f) - self.score(u);
            u = f;
        }
    }

    /// Text of a hypothesis fed from `state`: (next state, total delta).
    pub fn feed_text(&self, state: u32, text: &str) -> (u32, f32) {
        let mut u = state;
        let mut d = 0.0;
        for c in text.chars().filter_map(fold) {
            let (v, dd) = self.feed(u, c);
            u = v;
            d += dd;
        }
        (u, d)
    }

    /// Settles an open match at the end of a hypothesis.
    pub fn settle(&self, state: u32) -> f32 {
        // the end of the text is a word boundary
        if let Some(v) = self.goto(state, ' ')
            && self.nodes[v as usize].term
        {
            return self.params.completion + self.score(v) - self.score(state);
        }
        self.drop_open(state)
    }

    /// Delta that closes the open match at `state`: a completed phrase on its
    /// path keeps its bonus (+ completion), the rest is taken back.
    fn drop_open(&self, state: u32) -> f32 {
        match self.nodes[state as usize].done {
            Some(a) => self.params.completion + self.score(a) - self.score(state),
            None => -self.score(state),
        }
    }

    /// Total bias a complete text earns (tests, tools).
    pub fn text_bonus(&self, text: &str) -> f32 {
        let (u, d) = self.feed_text(SPACE, text);
        d + self.settle(u)
    }
}

/// Largest share of a phrase's letters biasing may change (edit distance
/// over the longer of the plain and biased letter strings, spaces ignored).
pub const MAX_EDIT_RATIO: f32 = 0.4;

/// Character edit distance.
fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let v = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
            cur.push(v);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// True when the letters of `biased` are a near-spelling of `plain`.
fn near_spelling(plain: &[String], biased: &[String]) -> bool {
    let a: Vec<char> = plain.iter().flat_map(|w| w.chars()).collect();
    let b: Vec<char> = biased.iter().flat_map(|w| w.chars()).collect();
    let longest = a.len().max(b.len());
    longest == 0 || (edit_distance(&a, &b) as f32) <= MAX_EDIT_RATIO * longest as f32
}

/// Folded words of `text` (see [`fold`]).
fn folded_words(text: &str) -> Vec<String> {
    let f: String = text.chars().filter_map(fold).collect();
    f.split(' ')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Word-level differences between `a` and `b` as hunks
/// `(a_start, a_end, b_start, b_end)` (half-open), from a longest-common-
/// subsequence alignment.
fn diff_hunks(a: &[String], b: &[String]) -> Vec<(usize, usize, usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let mut l = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i][j] = if a[i] == b[j] {
                l[i + 1][j + 1] + 1
            } else {
                l[i + 1][j].max(l[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut hunks = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            if let Some((si, sj)) = open.take() {
                hunks.push((si, i, sj, j));
            }
            i += 1;
            j += 1;
        } else {
            if open.is_none() {
                open = Some((i, j));
            }
            if j < m && (i == n || l[i][j + 1] >= l[i + 1][j]) {
                j += 1;
            } else {
                i += 1;
            }
        }
    }
    if let Some((si, sj)) = open {
        hunks.push((si, n, sj, m));
    }
    hunks
}

impl LexiconBias {
    /// Word spans `[start, end)` of `words` where a listed phrase occurs.
    fn phrase_spans(&self, words: &[String]) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        for p in &self.folded {
            let pw: Vec<&str> = p.split(' ').collect();
            if pw.len() > words.len() {
                continue;
            }
            for s in 0..=words.len() - pw.len() {
                if pw.iter().zip(&words[s..]).all(|(x, y)| *x == y) {
                    spans.push((s, s + pw.len()));
                }
            }
        }
        spans
    }

    /// How many listed phrases occur in `text` (tests, tools).
    pub fn phrases_in(&self, text: &str) -> usize {
        self.phrase_spans(&folded_words(text)).len()
    }

    /// Consensus guard, part 2: biasing may change words only into listed
    /// phrases. Every differing region of `biased` must overlap (or, for a
    /// pure deletion, touch) a listed phrase occurring in `biased`; a change
    /// anywhere else (an inserted or altered ordinary word) rejects the
    /// biased result. A region that replaces words must also be a
    /// near-spelling of them (v0.3.1): the listed phrase, read with the
    /// plain words in place of the changed ones, may differ in at most
    /// [`MAX_EDIT_RATIO`] of its letters, so a well-recognized ordinary word
    /// is never swapped for a lexicon term.
    pub fn changes_are_lexicon_phrases(&self, plain: &str, biased: &str) -> bool {
        let a = folded_words(plain);
        let b = folded_words(biased);
        let spans = self.phrase_spans(&b);
        diff_hunks(&a, &b).into_iter().all(|(as_, ae, bs, be)| {
            spans.iter().any(|&(ps, pe)| {
                if bs == be {
                    return ps <= bs && bs <= pe;
                }
                if !(ps < be && bs < pe) {
                    return false;
                }
                if as_ == ae {
                    // a pure insertion of (part of) a listed phrase
                    return true;
                }
                let (lo, hi) = (ps.min(bs), pe.max(be));
                let heard: Vec<String> = b[lo..bs]
                    .iter()
                    .chain(&a[as_..ae])
                    .chain(&b[be..hi])
                    .cloned()
                    .collect();
                near_spelling(&heard, &b[lo..hi])
            })
        })
    }
}

/// Spoken units in order, each with the number (word or digits) said right
/// before it, if any ([`spoken_units`]).
pub type SpokenUnits = Vec<(Option<String>, &'static str)>;

/// What the consensus guard compares: numbers with units, digit
/// identifiers and negation cues of the normalized text
/// ([`crate::processing::fidelity::signature`]), its number words, and its
/// spoken units with the number before each (v0.3.1).
pub fn protected_signature(text: &str) -> (Signature, usize, BTreeMap<String, usize>, SpokenUnits) {
    let normalized = normalize_with(text, &NormalizeOptions::default());
    let mut words = BTreeMap::new();
    for w in number_words(&normalized) {
        *words.entry(w).or_insert(0) += 1;
    }
    (
        signature(&normalized),
        count_negation_cues(&normalized),
        words,
        spoken_units(&normalized),
    )
}

impl tinyasr::Bias for LexiconBias {
    fn start(&self) -> u32 {
        SPACE
    }

    fn step(&self, state: u32, text: &str) -> (u32, f32) {
        self.feed_text(state, text)
    }

    fn abort(&self, state: u32) -> (u32, f32) {
        (ROOT, self.drop_open(state))
    }

    fn finish(&self, state: u32) -> f32 {
        self.settle(state)
    }

    fn max_blank_prob(&self) -> f32 {
        self.params.max_blank_prob
    }

    fn min_token_logp(&self) -> f32 {
        self.params.min_token_logp
    }

    fn accept(&self, plain: &str, biased: &str) -> bool {
        if !self.params.guard {
            return true;
        }
        if protected_signature(plain) != protected_signature(biased) {
            tracing::debug!("bias guard kept the unbiased words (protected content differed)");
            return false;
        }
        if !self.changes_are_lexicon_phrases(plain, biased) {
            tracing::debug!("bias guard kept the unbiased words (a change outside the lexicon)");
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinyasr::Bias;

    fn bias(phrases: &[&str]) -> LexiconBias {
        let p: Vec<String> = phrases.iter().map(|s| s.to_string()).collect();
        LexiconBias::from_phrases(
            &p,
            BiasParams {
                weight: 1.0,
                completion: 0.5,
                max_boost: 100.0,
                ..BiasParams::default()
            },
        )
    }

    #[test]
    fn a_completed_phrase_keeps_its_bonus_and_a_failed_prefix_nets_zero() {
        let b = bias(&["سی بی سی"]);
        // 6 letters + completion
        assert!((b.text_bonus("آزمایش سی بی سی ارسال شد") - 6.5).abs() < 1e-4);
        // «سی بی» then something else: cancelled
        assert!(b.text_bonus("سی بیمار").abs() < 1e-4);
        assert!(b.text_bonus("بیمار خوب است").abs() < 1e-4);
        // only at word starts
        assert!(b.text_bonus("کسی بی سیم").abs() < 1e-4);
    }

    #[test]
    fn pieces_and_separators_do_not_matter() {
        let b = bias(&["آی وی لاین"]);
        let (s1, d1) = b.step(b.start(), " آی");
        let (s2, d2) = b.step(s1, " وی");
        let (s3, d3) = b.step(s2, " لا");
        let (s4, d4) = b.step(s3, "ین");
        let total = d1 + d2 + d3 + d4 + b.finish(s4);
        assert!((total - (b.text_bonus("آی وی لاین"))).abs() < 1e-4);
        assert!((b.text_bonus("آی‌وی‌لاین") - b.text_bonus("آی وی لاین")).abs() < 1e-4);
        assert!((b.text_bonus("آي وي لاين") - b.text_bonus("آی وی لاین")).abs() < 1e-4);
    }

    #[test]
    fn overlapping_phrases_follow_failure_links() {
        // icefall/sherpa example: SHELF, HE, THE, HI over "she"
        let b = bias(&["she", "shelf", "he"]);
        assert!(b.text_bonus("she").abs() > 0.0);
        assert!((b.text_bonus("shelf") - 5.5).abs() < 1e-4);
        assert!(b.text_bonus("shell").abs() < 1e-4);
        assert!((b.text_bonus("he") - 2.5).abs() < 1e-4);
    }

    #[test]
    fn a_phrase_inside_a_failed_longer_match_keeps_its_bonus() {
        let b = bias(&["آی وی", "آی وی لاین"]);
        // «آی وی» (4 letters + 0.5) even though «آی وی ل…» did not become «آی وی لاین»
        assert!((b.text_bonus("آی وی لوله") - 4.5).abs() < 1e-4);
        assert!((b.text_bonus("آی وی لاین") - 8.5).abs() < 1e-4);
        assert!((b.text_bonus("آی وی") - 4.5).abs() < 1e-4);
    }

    #[test]
    fn the_bonus_is_capped() {
        let p = vec!["نیتروژن اوره خون".to_string()];
        let b = LexiconBias::from_phrases(
            &p,
            BiasParams {
                weight: 1.0,
                completion: 0.0,
                max_boost: 2.0,
                ..BiasParams::default()
            },
        );
        assert!((b.text_bonus("نیتروژن اوره خون") - 2.0).abs() < 1e-4);
    }

    #[test]
    fn abort_takes_back_a_partial_bonus() {
        let b = bias(&["سی بی سی"]);
        let (s, d) = b.step(b.start(), " سی");
        assert!(d > 0.0);
        let (_, back) = b.abort(s);
        assert!((d + back).abs() < 1e-4);
    }

    #[test]
    fn the_guard_rejects_changed_numbers_and_negations() {
        let b = bias(&["سی بی سی"]);
        assert!(b.accept("فشار ۱۲۰ روی ۸۰", "فشار ۱۲۰ روی ۸۰ سی بی سی"));
        assert!(!b.accept("دوز ۵ میلی گرم", "دوز ۵۰ میلی گرم"));
        assert!(!b.accept("دوز ۵ میلی گرم", "دوز ۵ میکروگرم"));
        assert!(!b.accept("درد ندارد", "درد دارد"));
        assert!(!b.accept("دو بار", "بی بار"));
        assert!(b.accept("سی بی سی ارسال شد", "سی‌بی‌سی ارسال شد"));
    }

    #[test]
    fn the_guard_rejects_changes_outside_lexicon_phrases() {
        let b = bias(&["آی وی لاین", "فلبیت", "پی او تو", "هموگلوبین"]);
        // a misheard spelling repaired into a listed phrase is fine
        assert!(b.accept("آیا ویلا این فیکس شد", "آی وی لاین فیکس شد"));
        assert!(b.accept("همو گلوبین پایین است", "هموگلوبین پایین است"));
        assert!(b.accept("پی او در ۹۶", "پی او تو ۹۶"));
        assert!(b.accept("فل بیت ندارد", "فلبیت ندارد"));
        // a well-recognized ordinary word is never swapped for a lexicon term
        // (v0.3.1): «فلویید» (fluid) stays «فلویید», split or not
        assert!(!b.accept("فلویید ندارد", "فلبیت ندارد"));
        assert!(!b.accept("فلو یید ندارد", "فلبیت ندارد"));
        assert!(!b.accept(
            "آیا ویلا این فیکس شد و فلویید ندارد",
            "آی وی لاین فیکس شد و فلبیت ندارد"
        ));
        // an inserted ordinary phrase is not
        assert!(!b.accept("آیا ویلا این فیکس شد", "آیا این است آی وی لاین فیکس شد"));
        assert!(!b.accept("بیمار خوب است", "بیمار خیلی خوب است"));
        // a deleted ordinary word is not
        assert!(!b.accept("بیمار امروز خوب است", "بیمار خوب است"));
    }

    #[test]
    fn the_guard_protects_spoken_number_words_with_their_units() {
        let b = bias(&["میلی اکی والان", "سی بی سی"]);
        // v0.3.1: a number word keeps its unit, digits or words
        assert!(!b.accept("بیست میلی گرم", "بیست میلی اکی والان"));
        assert!(!b.accept("پتاسیم ۲۰ میلی گرم", "پتاسیم ۲۰ میلی اکی والان"));
        assert!(!b.accept("میلی گرم", "میلی اکی والان"));
        assert!(!b.accept("پنج سی سی بی", "پنج سی بی سی"));
        assert!(b.accept("بیست میلی گرم سی بی سی", "بیست میلی گرم سی‌بی‌سی"));
    }

    #[test]
    fn the_builtin_lexicon_builds() {
        let lex = crate::processing::lexicon::Lexicon::builtin().unwrap();
        let b = LexiconBias::new(&lex, BiasParams::default());
        assert!(b.phrase_count() > 100);
        assert!(b.text_bonus("سی بی سی") > 0.0);
        assert!(b.text_bonus("بیمار در اتاق است").abs() < 1e-4);
    }
}
