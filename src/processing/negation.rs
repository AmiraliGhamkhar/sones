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
    spans.sort();
    spans
}

/// True if `text` contains any recognized negation/fidelity marker.
pub fn contains_negation(text: &str) -> bool {
    !find_negation_spans(text).is_empty()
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
