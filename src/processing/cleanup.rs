//! Deterministic cleanliness stage: disfluency removal and typography.
//!
//! Two pure, deterministic passes (no generative rewriting, no inference):
//!
//! * [`remove_disfluencies`] (gated by `processing.remove_fillers`, default
//!   on; runs after normalize, before terminology) drops standalone
//!   hesitation fillers (Persian «اِم», «اوم», «ممم», «اه»; English "um",
//!   "uh", lowercase "er") and collapses adjacent exact word repeats
//!   («فشار فشار» → «فشار»). Utterance-initial standalone «خب» is dropped
//!   too, but only at the start of the text or right after a sentence end.
//! * [`typography`] (always on; runs after terminology) converts ASCII
//!   `,` `;` `?` that directly follow Persian letters to `،` `؛` `؟`,
//!   separates touching Persian and Latin letters (ZWNJ for Persian suffixes
//!   on a Latin word, `CTها` → `CT‌ها`; a space otherwise), and tightens the
//!   spacing before and after punctuation.
//!
//! Clinical safety (binding, each case pinned by a test):
//! * a token inside, or next to, a protected numeric span (number, dose,
//!   unit, range, ratio, frequency code) or a negation span is never removed
//!   or collapsed, and no token carrying a digit is ever touched;
//! * negation words («نه نه», "no no") are never collapsed;
//! * grammatical Persian reduplication («کم کم», «قطره قطره») is kept;
//! * typography never edits a character inside a numeric span, never
//!   touches a character next to a digit, and never changes a digit.
//!
//! Every edit is a fixed table lookup or a character-class test, so the
//! stage is auditable and idempotent.

use crate::processing::negation::find_negation_spans;
use crate::processing::numbers::find_numeric_spans;

/// Zero-width non-joiner (Persian half-space).
const ZWNJ: char = '\u{200C}';

/// Punctuation that may lead or trail a token and is not part of its core.
const EDGE_PUNCT: &[char] = &[
    '.', ',', '،', ';', '؛', ':', '!', '?', '؟', '…', '"', '\'', '«', '»', '(', ')', '[', ']',
];

/// Marks that end a sentence.
const TERMINAL: &[char] = &['.', '!', '?', '؟', '…'];

/// Persian hesitation fillers removed wherever they stand alone.
const FA_FILLERS: &[&str] = &[
    "اِم",
    "اِ",
    "اوم",
    "اومم",
    "اوممم",
    "اه",
    "اهه",
    "ااا",
    "اااا",
    "آآ",
    "آآآ",
];

/// English fillers, matched case-insensitively.
const EN_FILLERS: &[&str] = &[
    "um", "umm", "ummm", "uh", "uhh", "uhhh", "uhm", "hmm", "hmmm", "erm",
];

/// English fillers matched only in exact lowercase ("ER" is the
/// emergency room and is never removed).
const EN_FILLERS_EXACT: &[&str] = &["er"];

/// Utterance-initial discourse fillers (only as the first word of a
/// sentence). «خوب» ("good") is deliberately absent.
const FA_INITIAL_FILLERS: &[&str] = &["خب", "خُب"];

/// Negation words that are never collapsed when repeated.
const NEGATION_WORDS: &[&str] = &[
    "نه", "نخیر", "هرگز", "هیچ", "no", "No", "NO", "not", "Not", "never", "none", "nor",
];

/// Grammatical reduplications kept verbatim (Persian adverbs of manner
/// and distributives, plus English forms that are grammatical repeats).
const KEEP_REPEATS: &[&str] = &[
    "کم",
    "آرام",
    "آهسته",
    "یواش",
    "تند",
    "قطره",
    "ذره",
    "دانه",
    "تکه",
    "لایه",
    "دسته",
    "گروه",
    "جور",
    "رنگ",
    "نم",
    "چکه",
    "پله",
    "خرد",
    "ریز",
    "دوتا",
    "یکی",
    "had",
    "that",
];

/// Persian names of Latin letters. Spelled-out abbreviations repeat them
/// legitimately («سی سی یو» = CCU, «پی پی دی» = PPD), so an adjacent repeat
/// of one of these is never collapsed (Phase 6 regression: «سی سی یو» lost
/// its first «سی» and CCU was not recognized). Single-character tokens
/// (`C C U`) are kept for the same reason.
const LETTER_NAMES: &[&str] = &[
    "ای",
    "آ",
    "بی",
    "سی",
    "دی",
    "اف",
    "جی",
    "اچ",
    "آی",
    "جِی",
    "کی",
    "کِی",
    "ال",
    "ام",
    "ان",
    "او",
    "پی",
    "کیو",
    "آر",
    "اس",
    "تی",
    "یو",
    "وی",
    "دبلیو",
    "اکس",
    "ایکس",
    "وای",
    "زد",
    "زی",
];

/// Persian suffixes joined to a Latin word with a ZWNJ instead of a space.
const FA_SUFFIXES: &[&str] = &[
    "ها",
    "های",
    "هایی",
    "ی",
    "ای",
    "اش",
    "شان",
    "هایش",
    "هایشان",
];

/// One whitespace-delimited token with its preceding separator.
#[derive(Debug, Clone)]
struct Token<'a> {
    sep: &'a str,
    text: &'a str,
    start: usize,
    end: usize,
}

fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut i = 0;
    let bytes_len = text.len();
    while i < bytes_len {
        let sep_start = i;
        while let Some(ch) = text[i..].chars().next() {
            if ch.is_whitespace() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        let sep = &text[sep_start..i];
        if i >= bytes_len {
            if !sep.is_empty() {
                tokens.push(Token {
                    sep,
                    text: "",
                    start: i,
                    end: i,
                });
            }
            break;
        }
        let start = i;
        while let Some(ch) = text[i..].chars().next() {
            if ch.is_whitespace() {
                break;
            }
            i += ch.len_utf8();
        }
        tokens.push(Token {
            sep,
            text: &text[start..i],
            start,
            end: i,
        });
    }
    tokens
}

/// Splits a token into (leading punctuation, core, trailing punctuation).
fn split_edges(token: &str) -> (&str, &str, &str) {
    let core_start = token.trim_start_matches(EDGE_PUNCT);
    let lead = &token[..token.len() - core_start.len()];
    let core = core_start.trim_end_matches(EDGE_PUNCT);
    let trail = &core_start[core.len()..];
    (lead, core, trail)
}

fn has_digit(text: &str) -> bool {
    text.chars().any(|c| c.is_numeric())
}

fn has_letter(text: &str) -> bool {
    text.chars().any(|c| c.is_alphabetic())
}

fn is_filler(core: &str) -> bool {
    FA_FILLERS.contains(&core)
        || EN_FILLERS_EXACT.contains(&core)
        || EN_FILLERS.iter().any(|f| f.eq_ignore_ascii_case(core))
        || is_mm_run(core)
}

/// «مم», «ممم», … (two or more Persian mim only) and "mm"/"mmm" are hums.
/// A single «م» and Latin "mm" next to a number (millimetres) never reach
/// here: the neighbor-digit guard keeps every token next to a number.
fn is_mm_run(core: &str) -> bool {
    let n = core.chars().count();
    n >= 2 && (core.chars().all(|c| c == 'م') || (n >= 3 && core.chars().all(|c| c == 'm')))
}

/// Removes standalone hesitation fillers and collapses adjacent exact word
/// repeats. See the module docs for the binding safety rules.
pub fn remove_disfluencies(text: &str) -> String {
    let tokens = tokenize(text);
    if tokens.is_empty() {
        return text.to_string();
    }
    let mut protected_spans: Vec<(usize, usize)> = find_numeric_spans(text)
        .into_iter()
        .map(|s| (s.start, s.end))
        .collect();
    protected_spans.extend(find_negation_spans(text));
    // Per token: overlaps a protected span, or carries a digit.
    let guarded: Vec<bool> = tokens
        .iter()
        .map(|t| {
            !t.text.is_empty()
                && (has_digit(t.text)
                    || protected_spans
                        .iter()
                        .any(|&(s, e)| s < t.end && t.start < e))
        })
        .collect();
    let neighbor_guarded = |i: usize| -> bool {
        guarded[i] || (i > 0 && guarded[i - 1]) || tokens.get(i + 1).is_some_and(|_| guarded[i + 1])
    };

    // Kept tokens: (separator, text, original index).
    let mut kept: Vec<(String, String, usize)> = Vec::with_capacity(tokens.len());
    let mut pending_sep: Option<String> = None;
    for (i, tok) in tokens.iter().enumerate() {
        if tok.text.is_empty() {
            // Trailing whitespace: keep as-is.
            kept.push((tok.sep.to_string(), String::new(), i));
            continue;
        }
        let (lead, core, trail) = split_edges(tok.text);
        let at_sentence_start = kept
            .iter()
            .rev()
            .find(|(_, t, _)| !t.is_empty())
            .is_none_or(|(_, t, _)| {
                t.trim_end_matches(['"', '\'', '»', ')', ']'])
                    .ends_with(TERMINAL)
            });
        let trail_ok = trail
            .chars()
            .all(|c| matches!(c, ',' | '،' | '.' | '!' | '?' | '؟' | '…'));

        let filler = lead.is_empty()
            && trail_ok
            && !neighbor_guarded(i)
            && (is_filler(core) || (at_sentence_start && FA_INITIAL_FILLERS.contains(&core)));
        if filler {
            // A sentence end carried by the filler moves to the previous word.
            let terminal: String = trail.chars().filter(|c| TERMINAL.contains(c)).collect();
            if !terminal.is_empty()
                && let Some(last) = kept.iter_mut().rev().find(|(_, t, _)| !t.is_empty())
                && !last.1.ends_with(TERMINAL)
            {
                let trimmed = last
                    .1
                    .trim_end_matches([',', '،', ';', '؛', ':'])
                    .to_string();
                last.1 = trimmed + &terminal;
            }
            if tok.sep.contains('\n') && pending_sep.is_none() {
                pending_sep = Some(tok.sep.to_string());
            }
            continue;
        }

        // Adjacent exact repeat of the previous kept word.
        if let Some(prev_pos) = kept.iter().rposition(|(_, t, _)| !t.is_empty()) {
            let (_, prev_text, prev_idx) = &kept[prev_pos];
            let prev_idx = *prev_idx;
            let (p_lead, p_core, p_trail) = split_edges(prev_text);
            let before_prev_guarded = prev_idx > 0 && guarded[prev_idx - 1];
            let next_guarded = tokens.get(i + 1).is_some_and(|_| guarded[i + 1]);
            let repeat = lead.is_empty()
                && p_trail.is_empty()
                && p_core == core
                && !p_core.is_empty()
                && has_letter(core)
                && !has_digit(core)
                && !guarded[i]
                && !guarded[prev_idx]
                && !before_prev_guarded
                && !next_guarded
                && !tok.sep.contains('\n')
                && !NEGATION_WORDS.contains(&core)
                && !KEEP_REPEATS.contains(&core)
                && !LETTER_NAMES.contains(&core)
                && core.chars().count() > 1;
            if repeat {
                let merged = format!("{p_lead}{p_core}{trail}");
                kept[prev_pos].1 = merged;
                continue;
            }
        }

        let sep = match pending_sep.take() {
            Some(s) if !tok.sep.contains('\n') => s,
            _ => tok.sep.to_string(),
        };
        kept.push((sep, tok.text.to_string(), i));
    }

    let mut out = String::with_capacity(text.len());
    for (sep, t, _) in &kept {
        out.push_str(sep);
        out.push_str(t);
    }
    // A filler removed at the very start leaves the next word's separator.
    let leading_ws = text.len() - text.trim_start().len();
    let out_trimmed = out.trim_start_matches([' ', '\t']);
    if leading_ws == 0 {
        out_trimmed.to_string()
    } else {
        out
    }
}

/// Persian/Arabic-script letter (including combining marks), not a digit
/// and not punctuation.
pub fn is_persian_letter(ch: char) -> bool {
    matches!(ch,
        '\u{0621}'..='\u{063A}'
        | '\u{0641}'..='\u{065F}'
        | '\u{066E}'..='\u{06D3}'
        | '\u{06D5}'
        | '\u{06FA}'..='\u{06FF}')
}

/// Latin letter (ASCII, Latin-1/Extended-A/B, and the micro sign).
pub fn is_latin_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || matches!(ch, '\u{00C0}'..='\u{024F}' | 'µ' | 'μ') && ch != '×' && ch != '÷'
}

fn in_spans(spans: &[(usize, usize)], byte: usize) -> bool {
    spans.iter().any(|&(s, e)| s <= byte && byte < e)
}

fn numeric_spans(text: &str) -> Vec<(usize, usize)> {
    find_numeric_spans(text)
        .into_iter()
        .map(|s| (s.start, s.end))
        .collect()
}

/// Typography pass (always on): Persian punctuation after Persian letters,
/// Persian/Latin letter separation, punctuation spacing. Never edits inside
/// a numeric span or next to a digit.
pub fn typography(text: &str) -> String {
    let out = persian_punctuation(text);
    let out = separate_scripts(&out);
    let out = punctuation_spacing(&out);
    collapse_spaces(&out)
}

/// `,` `;` `?` after a Persian letter (spaces between allowed) become `،` `؛` `؟`, unless a
/// digit touches the mark or it sits in a numeric span.
fn persian_punctuation(text: &str) -> String {
    let spans = numeric_spans(text);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len());
    for (k, &(byte, ch)) in chars.iter().enumerate() {
        let mapped = match ch {
            ',' => '،',
            ';' => '؛',
            '?' => '؟',
            _ => {
                out.push(ch);
                continue;
            }
        };
        // Nearest non-space character before the mark ("تب , سرفه").
        let prev = chars[..k].iter().rev().map(|&(_, c)| c).find(|&c| c != ' ');
        let touching_digit = k.checked_sub(1).is_some_and(|j| chars[j].1.is_numeric());
        let next = chars.get(k + 1).map(|&(_, c)| c);
        let convert = prev.is_some_and(is_persian_letter)
            && !touching_digit
            && !next.is_some_and(|c| c.is_numeric())
            && !in_spans(&spans, byte);
        out.push(if convert { mapped } else { ch });
    }
    out
}

/// Inserts a separator where a Persian letter touches a Latin letter:
/// a ZWNJ when the Persian run after a Latin word is a plural/possessive
/// suffix, a space otherwise. Numeric spans are skipped.
fn separate_scripts(text: &str) -> String {
    let spans = numeric_spans(text);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len() + 8);
    for (k, &(byte, ch)) in chars.iter().enumerate() {
        if k > 0 {
            let (pbyte, prev) = chars[k - 1];
            let boundary = (is_latin_letter(prev) && is_persian_letter(ch))
                || (is_persian_letter(prev) && is_latin_letter(ch));
            if boundary && !in_spans(&spans, pbyte) && !in_spans(&spans, byte) {
                if is_latin_letter(prev) {
                    let run: String = chars[k..]
                        .iter()
                        .map(|&(_, c)| c)
                        .take_while(|&c| is_persian_letter(c) || c == ZWNJ)
                        .collect();
                    let after = chars.get(k + run.chars().count()).map(|&(_, c)| c);
                    let ends_word = after.is_none_or(|c| !is_latin_letter(c) && c != ZWNJ);
                    if ends_word && FA_SUFFIXES.contains(&run.as_str()) {
                        out.push(ZWNJ);
                    } else {
                        out.push(' ');
                    }
                } else {
                    out.push(' ');
                }
            }
        }
        out.push(ch);
    }
    out
}

/// No space before `، ؛ ؟ ! , ; : . ) ] »` when a letter precedes the
/// space run and no digit follows the mark; no space after `( [ «` before a
/// letter; one space after `، ؛ ؟ ! , ;` and after `.` (when a Persian
/// letter is on either side) before a letter.
fn punctuation_spacing(text: &str) -> String {
    const NO_SPACE_BEFORE: &[char] = &['،', '؛', '؟', '!', ',', ';', ':', '.', ')', ']', '»'];
    const SPACE_AFTER: &[char] = &['،', '؛', '؟', '!', ',', ';'];
    const OPENERS: &[char] = &['(', '[', '«'];
    let spans = numeric_spans(text);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let letter = |c: char| is_persian_letter(c) || is_latin_letter(c);
    let mut out = String::with_capacity(text.len() + 8);
    let mut k = 0;
    while k < chars.len() {
        let (byte, ch) = chars[k];
        // Space run before a closing/separating mark.
        if ch == ' ' {
            let mut j = k;
            while j < chars.len() && chars[j].1 == ' ' {
                j += 1;
            }
            let prev = k.checked_sub(1).map(|p| chars[p].1);
            let mark = chars.get(j).map(|&(_, c)| c);
            let after_mark = chars.get(j + 1).map(|&(_, c)| c);
            let drop_before = mark.is_some_and(|m| NO_SPACE_BEFORE.contains(&m))
                && prev.is_some_and(|p| letter(p) || p == ')' || p == '»')
                && !after_mark.is_some_and(|c| c.is_numeric())
                && !in_spans(&spans, chars[j].0);
            let drop_after_opener = prev.is_some_and(|p| OPENERS.contains(&p))
                && mark.is_some_and(letter)
                && !in_spans(&spans, byte);
            if drop_before || drop_after_opener {
                k = j;
                continue;
            }
            for &(_, c) in &chars[k..j] {
                out.push(c);
            }
            k = j;
            continue;
        }
        out.push(ch);
        let prev = k.checked_sub(1).map(|p| chars[p].1);
        let next = chars.get(k + 1).map(|&(_, c)| c);
        let wants_space = if SPACE_AFTER.contains(&ch) {
            prev.is_some_and(|p| !p.is_numeric())
        } else if ch == '.' {
            prev.is_some_and(is_persian_letter) || next.is_some_and(is_persian_letter)
        } else {
            false
        };
        if wants_space
            && prev.is_some_and(|p| letter(p) || matches!(p, ')' | '»'))
            && next.is_some_and(letter)
            && !in_spans(&spans, byte)
        {
            out.push(' ');
        }
        k += 1;
    }
    out
}

/// Runs of two or more plain spaces become one (newlines untouched).
fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        if ch == ' ' {
            if !last_space {
                out.push(ch);
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fillers_removed_and_repeats_collapsed() {
        assert_eq!(remove_disfluencies("اوم فشار فشار خون"), "فشار خون");
        assert_eq!(remove_disfluencies("um the the patient"), "the patient");
    }

    #[test]
    fn typography_basics() {
        assert_eq!(typography("بیمار, تب دارد"), "بیمار، تب دارد");
        assert_eq!(typography("سابقه CTها"), "سابقه CT\u{200C}ها");
    }
}
