//! Conservative, deterministic negation/fidelity guard.
//!
//! Ported from the reference implementation
//! (<https://github.com/AmiraliGhamkhar/deepgram-fa-speech> @ `95c36d6c`,
//! `medical_stt/processing/negation.py`). This is NOT clinical NLP and makes
//! no attempt at full negation scope detection. One narrow guarantee:
//! terminology rules are never applied inside a recognized negation/fidelity
//! marker (so a negated finding cannot be flipped into a positive one), and
//! common negation phrases are never altered by normalization or rewriting.

/// Negation/fidelity markers, in the reference's shipped order.
///
/// `رد` alone is deliberately absent (it occurs inside `درصد` and `مرداد`);
/// only the complete verb forms are listed. `نفی` is listed with a known
/// collision inside `نفیس` — false positives only protect more text, which is
/// the safe direction for a guard like this.
pub const NEGATION_MARKERS: &[&str] = &[
    "وجود ندارد",
    "وجود نداشت",
    "مشاهده نشد",
    "منفی است",
    "رد می\u{200c}شود",
    "رد میشود",
    "رد می شود",
    "رد شد",
    "رد گردید",
    "شواهدی از",
    "بدون",
    "فاقد",
    "هیچ",
    "ندارد",
    "نداشت",
    "نیست",
    "نبود",
    "نشد",
    "نشود",
    "نمی\u{200c}شود",
    "نمیشود",
    "نمی شود",
    "منفی",
    "نفی",
];

/// Markers sorted longest-first (reference `_SORTED_MARKERS`): the regex
/// alternation matches the longest marker at each position.
fn sorted_markers() -> Vec<&'static str> {
    let mut markers: Vec<&'static str> = NEGATION_MARKERS.to_vec();
    markers.sort_by_key(|m| std::cmp::Reverse(m.chars().count()));
    markers
}

/// Byte-offset spans (start, end) of negation markers, non-overlapping,
/// longest match first at each position (reference `find_negation_spans`).
pub fn find_negation_spans(text: &str) -> Vec<(usize, usize)> {
    let markers = sorted_markers();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut occupied: Vec<bool> = vec![false; text.len()];
    for (start, _) in text.char_indices() {
        if occupied.get(start).copied().unwrap_or(true) {
            continue;
        }
        for marker in &markers {
            let end = start + marker.len();
            if text.len() >= end && text.is_char_boundary(end) && &text[start..end] == *marker {
                if occupied[start..end].iter().any(|&o| o) {
                    break;
                }
                for slot in &mut occupied[start..end] {
                    *slot = true;
                }
                spans.push((start, end));
                break;
            }
        }
    }
    // Step 1: whole-word cues (English negators, `ن`-verbs, `عدم`, `نه`)
    // are protected too, unless a substring marker already covers them.
    for (start, end) in find_negation_cue_spans(text) {
        if occupied[start..end].iter().any(|&o| o) {
            continue;
        }
        for slot in &mut occupied[start..end] {
            *slot = true;
        }
        spans.push((start, end));
    }
    spans.sort();
    spans
}

/// True if `text` contains any recognized negation/fidelity marker.
pub fn contains_negation(text: &str) -> bool {
    !find_negation_spans(text).is_empty()
}

// ---------------------------------------------------------------------------
// Step 1: negation *cues* — whole-word Persian and English negators.
//
// [`NEGATION_MARKERS`] are matched as substrings (the reference behavior).
// The cue lexicon below is matched per whole token, so it can include short
// words (`no`, `not`, `نه`) and the open class of `ن`-prefixed Persian verbs
// without colliding with `نبض`, `نرمال`, `note` or `normal`. Cue tokens are
// added to the protected spans of [`find_negation_spans`] and counted by
// [`count_negation_cues`] for the final fidelity guard
// ([`super::fidelity`]).
// ---------------------------------------------------------------------------

/// English negation cues (lowercase, whole words). `non-` prefixed words and
/// `n't` contractions are recognized in [`is_english_cue`].
pub const ENGLISH_NEGATION_CUES: &[&str] = &[
    "no", "not", "nor", "never", "none", "neither", "denies", "denied", "deny", "denying",
    "negative", "without", "absent", "cannot",
];

/// Persian standalone negation words (whole tokens).
pub const PERSIAN_NEGATION_WORDS: &[&str] = &[
    "نه",
    "نخیر",
    "هرگز",
    "عدم",
    "منفی",
    "بدون",
    "فاقد",
    "هیچ",
    "نفی",
    "انکار",
];

/// Verb stems (past and present) that take the negative prefix `ن`. Stems
/// whose `ن`-form is a common non-negated word are deliberately absent:
/// `زد` (`نزد` = "at / near"), `مود` (`نمود` = "did"), `شان` (`نشان`).
const PERSIAN_NEG_STEMS: &[&str] = &[
    "داشت",
    "دار",
    "بود",
    "باش",
    "شد",
    "شو",
    "کرد",
    "کن",
    "دید",
    "بین",
    "گرفت",
    "گیر",
    "خورد",
    "خور",
    "رفت",
    "رو",
    "یافت",
    "یاب",
    "گردید",
    "گرد",
    "کشید",
    "کش",
    "داد",
    "ده",
    "خواست",
    "خواه",
    "توانست",
    "توان",
    "دانست",
    "دان",
    "گفت",
    "گو",
    "آمد",
    "آی",
    "یامد",
    "یاید",
    "پذیرفت",
    "پذیر",
    "ساخت",
    "ساز",
    "نشست",
    "نشین",
];

/// Verb endings allowed after a negated stem (`ندارد`, `نکرده‌اند`).
const PERSIAN_NEG_ENDINGS: &[&str] = &[
    "",
    "م",
    "ی",
    "د",
    "یم",
    "ید",
    "ند",
    "ه",
    "ن",
    "ست",
    "ه\u{200c}است",
    "ه\u{200c}اند",
    "ه\u{200c}ام",
    "ه\u{200c}ای",
    "ه\u{200c}ایم",
    "ه\u{200c}اید",
    "هاست",
    "هاند",
    "ه\u{200c}بود",
];

/// Complete negated forms that the stem table does not produce.
const PERSIAN_NEG_FORMS: &[&str] = &[
    "نباید",
    "نبایست",
    "نبایستی",
    "نیست",
    "نیستند",
    "نیستم",
    "نیستی",
    "نیستیم",
    "نیستید",
];

/// Tokens after `رد` that make it the verb "ruled out" (`رد شد`).
const RAD_VERBS: &[&str] = &[
    "شد",
    "شده",
    "شود",
    "گردید",
    "گردد",
    "کرد",
    "کردند",
    "کرده",
    "نمود",
    "می\u{200c}شود",
    "میشود",
    "می",
];

fn strip_token(token: &str) -> &str {
    token
        .trim_matches(|c: char| !(c.is_alphanumeric() || c == '\u{200c}' || c == '-' || c == '\''))
        .trim_matches(|c: char| c == '\u{200c}' || c == '-' || c == '\'')
}

/// True for an English negation cue token (any case).
pub fn is_english_cue(token: &str) -> bool {
    let lower = token.to_lowercase();
    let lower = lower.replace('\u{2019}', "'");
    ENGLISH_NEGATION_CUES.contains(&lower.as_str())
        || (lower.starts_with("non-") && lower.len() > 4)
        || (lower.ends_with("n't") && lower.len() > 3)
}

/// True for a Persian negation cue token (whole word, ZWNJ kept inside).
pub fn is_persian_cue(token: &str) -> bool {
    if PERSIAN_NEGATION_WORDS.contains(&token) || PERSIAN_NEG_FORMS.contains(&token) {
        return true;
    }
    // نمی‌شود / نمیشود / نمی (when ASR split the verb with a space).
    if token == "نمی" || (token.starts_with("نمی") && token.chars().count() > 4) {
        return true;
    }
    let Some(rest) = token.strip_prefix('ن') else {
        return false;
    };
    PERSIAN_NEG_STEMS.iter().any(|stem| {
        rest.strip_prefix(stem)
            .is_some_and(|ending| PERSIAN_NEG_ENDINGS.contains(&ending))
    })
}

/// Whole-word tokens of `text` with byte offsets (whitespace and punctuation
/// split; ZWNJ, hyphen and apostrophe stay inside a token).
fn word_tokens(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in text.char_indices() {
        let inside = ch.is_alphanumeric()
            || ch == '\u{200c}'
            || is_arabic_mark(ch)
            || ((ch == '-' || ch == '\'' || ch == '\u{2019}') && start.is_some());
        match (inside, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out.into_iter()
        .filter_map(|(s, e)| {
            let token = &text[s..e];
            let core = strip_token(token);
            if core.is_empty() {
                return None;
            }
            let offset = token.find(core).unwrap_or(0);
            Some((s + offset, s + offset + core.len()))
        })
        .collect()
}

/// Arabic harakat (kasra, fatha, …) and hamza above stay in a token.
fn is_arabic_mark(ch: char) -> bool {
    matches!(ch, '\u{064B}'..='\u{065F}' | '\u{0670}')
}

/// Byte spans of whole-word negation cues (Persian and English).
pub fn find_negation_cue_spans(text: &str) -> Vec<(usize, usize)> {
    let tokens = word_tokens(text);
    let mut spans = Vec::new();
    for (k, &(s, e)) in tokens.iter().enumerate() {
        let token = &text[s..e];
        if is_english_cue(token) || is_persian_cue(token) {
            spans.push((s, e));
        } else if token == "رد"
            && let Some(&(ns, ne)) = tokens.get(k + 1)
            && RAD_VERBS.contains(&&text[ns..ne])
        {
            spans.push((s, ne));
        }
    }
    spans
}

/// Number of negation cues in `text`: whole-word Persian and English
/// negators (each `ن`-verb, `نمی`-verb, `نه`, `عدم`, `منفی`, `بدون`, …,
/// `no`, `not`, `denies`, `negative`, `without`, `absent`, `non-…`), with
/// `رد` + verb («رد شد») counted once. The fidelity guard requires this
/// count to be identical before and after every rewriting stage.
pub fn count_negation_cues(text: &str) -> usize {
    find_negation_cue_spans(text).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker_texts(text: &str) -> Vec<String> {
        find_negation_spans(text)
            .into_iter()
            .map(|(s, e)| text[s..e].to_string())
            .collect()
    }

    #[test]
    fn past_tense_and_denial_markers_match() {
        assert!(contains_negation("بیمار شکایتی نداشت"));
        assert!(contains_negation("توده\u{200c}ای دیده نشد"));
        assert_eq!(marker_texts("نفی سابقه دیابت"), ["نفی"]);
    }

    #[test]
    fn longest_marker_wins_at_a_position() {
        // "منفی است" beats "منفی"; "منفی" itself beats "نفی" at offset 1.
        assert_eq!(marker_texts("جواب منفی است"), ["منفی است"]);
        assert_eq!(marker_texts("جواب منفی بود"), ["منفی"]);
    }

    #[test]
    fn bare_rah_is_not_a_marker() {
        // "رد" alone would false-positive on "درصد" and "مرداد".
        assert!(!contains_negation("دما 37.2 درصد"));
        assert!(!contains_negation("مرداد ماه"));
    }

    #[test]
    fn spaced_miproblem_spellings_all_match() {
        for text in [
            "درمان رد می\u{200c}شود",
            "درمان رد میشود",
            "درمان رد می شود",
        ] {
            assert!(contains_negation(text), "{text:?}");
        }
    }
}
