//! Numeric span protection.
//!
//! Ported from the reference implementation
//! (<https://github.com/AmiraliGhamkhar/deepgram-fa-speech> @ `95c36d6c`,
//! `medical_stt/processing/numbers.py`). The scanners are hand-rolled (the
//! crate set is vendored and pinned; the Rust `regex` crate is not among
//! them and its lookbehind-free set could not express the reference guards
//! anyway) and reproduce the reference semantics: patterns are tried most
//! specific first (date → time → ratio → range → number+unit → percent →
//! bare number), a claimed region is never overlapped by later patterns, and
//! the surrounding-letter guards keep "BP120/80", "دکستروز5 درصد" and "CO2"
//! attached to their numbers.
//!
//! Every span this module returns is a **protection** claim: terminology
//! rules may never rewrite inside one (except fully inside an explicitly
//! `numeric_in_source`-flagged rule), so a dose, route, frequency, blood
//! pressure or SpO2 expression survives verbatim.
//!
//! Spec extensions beyond the reference (each tested in
//! `tests/processing_numbers.rs`):
//! * medication frequency codes (`q8h`, `BID`, `TID`, `QID`, `QOD`, `QD`,
//!   `PRN`, `STAT`) as whole-token protected spans;
//! * Persian time units (`ساعت`, `هفته`, `ماه`, `دقیقه`) so "8 ساعت" style
//!   durations/frequencies are protected;
//! * the Persian ratio connector "روی" so "140 روی 90" (blood pressure the
//!   way it is dictated in Persian) is one protected expression.
//!
//! Digit scope: ASCII `0-9`, Arabic-Indic `٠-٩` and Persian `۰-۹`. After the
//! normalize stage these are the only decimal digits that can appear in the
//! product's supported scripts (NFKC folds superscripts and other
//! compatibility forms to ASCII).

/// A protected numeric expression region (byte offsets into the text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumericSpan {
    /// Start byte offset (inclusive).
    pub start: usize,
    /// End byte offset (exclusive).
    pub end: usize,
}

/// Char-index pattern scanner: matches as (start_idx, end_idx) pairs.
type PatternFn = fn(&[(usize, char)]) -> Vec<(usize, usize)>;

/// Finds the protected numeric spans of `text`.
///
/// Equivalent of `numbers.py::find_numeric_spans`: pattern-priority claims
/// with an occupied mask; earlier (more specific) patterns win overlaps.
pub fn find_numeric_spans(text: &str) -> Vec<NumericSpan> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut occupied: Vec<bool> = vec![false; chars.len()];
    let mut spans: Vec<NumericSpan> = Vec::new();

    const PATTERNS: [PatternFn; 10] = [
        pat_date,
        pat_time,
        pat_ratio,
        pat_persian_ratio,
        pat_range,
        pat_frequency_code,
        pat_number_with_unit,
        pat_number_with_time_unit,
        pat_percent,
        pat_bare_number,
    ];
    for pat in PATTERNS {
        for (start_idx, end_idx) in pat(&chars) {
            if occupied[start_idx..end_idx].iter().any(|&o| o) {
                continue;
            }
            for slot in &mut occupied[start_idx..end_idx] {
                *slot = true;
            }
            spans.push(NumericSpan {
                start: chars[start_idx].0,
                end: chars.get(end_idx).map(|(b, _)| *b).unwrap_or(text.len()),
            });
        }
    }

    spans.sort_by_key(|s| s.start);
    spans
}

/// True when `[start, end)` lies fully inside one of `spans` (reference
/// `is_inside_numeric_span`).
pub fn is_inside_numeric_span(spans: &[NumericSpan], start: usize, end: usize) -> bool {
    spans
        .iter()
        .any(|s| s.start <= start && end <= s.end && s.end > s.start)
}

// ---------------------------------------------------------------------------
// Character classes and guards (reference `_NUM`, guards).
// ---------------------------------------------------------------------------

/// `\d` of the reference regexes (Unicode decimal digits).
fn is_digit(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

/// Left guard `(?<![\d.,٫٬])` at char index `i`.
fn left_ok(chars: &[(usize, char)], i: usize) -> bool {
    match i.checked_sub(1).map(|j| chars[j].1) {
        None => true,
        Some(c) => !(is_digit(c) || matches!(c, '.' | ',' | '\u{066B}' | '\u{066C}')),
    }
}

/// Right guard `(?!\\d|[.,٫٬]\\d)` after char index `end` (exclusive).
fn right_ok(chars: &[(usize, char)], end: usize) -> bool {
    if end >= chars.len() {
        return true;
    }
    let c = chars[end].1;
    if is_digit(c) {
        return false;
    }
    if matches!(c, '.' | ',' | '\u{066B}' | '\u{066C}') {
        if let Some(next) = chars.get(end + 1) {
            if is_digit(next.1) {
                return false;
            }
        }
    }
    true
}

/// `_NUM = \d+([.,]\d+)?` at char index `i`, greedy; returns end index.
fn match_num(chars: &[(usize, char)], i: usize) -> Option<usize> {
    if i >= chars.len() || !is_digit(chars[i].1) {
        return None;
    }
    let mut j = i;
    while j < chars.len() && is_digit(chars[j].1) {
        j += 1;
    }
    if j + 1 < chars.len() && matches!(chars[j].1, '.' | ',') && is_digit(chars[j + 1].1) {
        j += 1;
        while j < chars.len() && is_digit(chars[j].1) {
            j += 1;
        }
    }
    Some(j)
}

/// `\d{min,max}` match starting at `i` (greedy up to `max`).
fn match_digits_n(chars: &[(usize, char)], i: usize, min: usize, max: usize) -> Option<usize> {
    let mut total = 0;
    while total < max && i + total < chars.len() && is_digit(chars[i + total].1) {
        total += 1;
    }
    if total >= min { Some(i + total) } else { None }
}

fn skip_spaces(chars: &[(usize, char)], mut i: usize) -> usize {
    while i < chars.len() && matches!(chars[i].1, ' ' | '\t') {
        i += 1;
    }
    i
}

// ---------------------------------------------------------------------------
// Units (reference alternation, longest first, case-insensitive).
// ---------------------------------------------------------------------------

const PERSIAN_ZWNJ: char = '\u{200c}';

/// Tries one literal unit token at char index `i`, returning end index.
fn unit_literal(chars: &[(usize, char)], i: usize, token: &str, fold_case: bool) -> Option<usize> {
    let mut j = i;
    for want in token.chars() {
        let have = chars.get(j)?.1;
        let matched = if fold_case {
            have.eq_ignore_ascii_case(&want)
        } else {
            have == want
        };
        if !matched {
            return None;
        }
        j += 1;
    }
    Some(j)
}

/// Persian compound unit "PART1[ \u200c]?PART2" (میلی‌گرم / میلی‌گرم / میلیگرم).
fn unit_persian_compound(
    chars: &[(usize, char)],
    i: usize,
    part1: &str,
    part2: &str,
) -> Option<usize> {
    let j = unit_literal(chars, i, part1, false)?;
    if j < chars.len() && matches!(chars[j].1, ' ' | PERSIAN_ZWNJ) {
        if let Some(k) = unit_literal(chars, j + 1, part2, false) {
            return Some(k);
        }
    }
    unit_literal(chars, j, part2, false)
}

/// Unit alternation (reference `UNITS`, longest-first priority list).
/// Returns the end index of the unit matched at `i`.
fn match_unit(chars: &[(usize, char)], i: usize, time_units: bool) -> Option<usize> {
    if time_units {
        // Spec extension set: time units only.
        for token in ["دقیقه", "ساعت", "هفته", "ماه"] {
            if let Some(end) = unit_literal(chars, i, token, false) {
                return Some(end);
            }
        }
        return None;
    }
    // Latin units, exactly the reference alternation order (case-insensitive).
    for token in [
        "mg/kg/day",
        "mg/kg",
        "mcg/kg",
        "mmHg",
        "mmol/l",
        "mEq/l",
        "mcg",
        "mg",
        "ml",
        "mm",
        "km",
        "kg",
        "cm",
        "cc",
        "g",
        "l",
        "IU",
    ] {
        if let Some(end) = unit_literal(chars, i, token, true) {
            return Some(end);
        }
    }
    if let Some(end) = unit_literal(chars, i, "units", true) {
        return Some(end);
    }
    if let Some(end) = unit_literal(chars, i, "unit", true) {
        return Some(end);
    }
    if let Some(end) = unit_literal(chars, i, "bpm", true) {
        return Some(end);
    }
    for token in ["C", "F"] {
        if let Some(end) = unit_literal(chars, i, token, true) {
            return Some(end);
        }
    }
    // Persian units, reference order; compounds accept ZWNJ or space.
    for token in ["درصد", "درجه", "کیلوگرم"] {
        if let Some(end) = unit_literal(chars, i, token, false) {
            return Some(end);
        }
    }
    for (part1, part2) in [
        ("میلی", "گرم"),
        ("میلی", "لیتر"),
        ("میلی", "مول"),
        ("سانتی", "متر"),
    ] {
        if let Some(end) = unit_persian_compound(chars, i, part1, part2) {
            return Some(end);
        }
    }
    for token in ["گرم", "روز"] {
        if let Some(end) = unit_literal(chars, i, token, false) {
            return Some(end);
        }
    }
    None
}

/// Optional `[ \t]+(IV|IM|SC|PO)` route suffix (one or more spaces first,
/// like the reference).
fn match_route(chars: &[(usize, char)], i: usize) -> Option<usize> {
    if i >= chars.len() || !matches!(chars[i].1, ' ' | '\t') {
        return None;
    }
    let j = skip_spaces(chars, i);
    for token in ["IV", "IM", "SC", "PO"] {
        if let Some(end) = unit_literal(chars, j, token, true) {
            return Some(end);
        }
    }
    None
}

/// Optional `[ \t]*units` tail of a value expression ("5 - 10 mg").
fn match_trailing_unit(chars: &[(usize, char)], i: usize) -> usize {
    let s = skip_spaces(chars, i);
    match_unit(chars, s, false).unwrap_or(i)
}

// ---------------------------------------------------------------------------
// Patterns (each returns (start_idx, end_idx) char-index pairs).
// ---------------------------------------------------------------------------

/// `\d{1,4}[-/]\d{1,2}[-/]\d{1,4}` with guards (one contiguous span).
fn pat_date(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        if let Some(end) = match_date_at(chars, i) {
            if right_ok(chars, end) {
                out.push((i, end));
            }
        }
    }
    out
}

/// Greedy-with-backtracking date match, as the regex would find it.
fn match_date_at(chars: &[(usize, char)], i: usize) -> Option<usize> {
    for a in (1..=4).rev() {
        let Some(j) = match_digits_n(chars, i, 1, a) else {
            continue;
        };
        if j >= chars.len() || !matches!(chars[j].1, '-' | '/') {
            continue;
        }
        for b in (1..=2).rev() {
            let Some(k) = match_digits_n(chars, j + 1, 1, b) else {
                continue;
            };
            if k >= chars.len() || !matches!(chars[k].1, '-' | '/') {
                continue;
            }
            for c in (1..=4).rev() {
                if let Some(end) = match_digits_n(chars, k + 1, 1, c) {
                    return Some(end);
                }
            }
        }
    }
    None
}

/// `\d{1,2}:\d{2}` with guards.
fn pat_time(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        for take in (1..=2).rev() {
            let Some(j) = match_digits_n(chars, i, 1, take) else {
                continue;
            };
            if j < chars.len() && chars[j].1 == ':' {
                if let Some(k) = match_digits_n(chars, j + 1, 2, 2) {
                    if right_ok(chars, k) {
                        out.push((i, k));
                    }
                }
                break;
            }
        }
    }
    out
}

/// `_NUM\s*[x×/]\s*_NUM([ \t]*units)?` — ratio / blood pressure.
fn pat_ratio(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    pat_ratio_with(chars, |c| matches!(c, 'x' | 'X' | '×' | '/'))
}

/// Spec extension: `_NUM\s*روی\s*_NUM([ \t]*units)?` — Persian blood
/// pressure ("140 روی 90").
fn pat_persian_ratio(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    pat_ratio_with(chars, |c| c == 'ر')
}

fn pat_ratio_with(
    chars: &[(usize, char)],
    sep_start: impl Fn(char) -> bool,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        let Some(j) = match_num(chars, i) else {
            continue;
        };
        let s = skip_spaces(chars, j);
        if s >= chars.len() || !sep_start(chars[s].1) {
            continue;
        }
        // 'x'/'×'/'/' are single chars; "روی" is a three-char word.
        let after_sep = if chars[s].1 == 'ر' {
            match unit_literal(chars, s, "روی", false) {
                Some(end) => end,
                None => continue,
            }
        } else {
            s + 1
        };
        let t = skip_spaces(chars, after_sep);
        let Some(k) = match_num(chars, t) else {
            continue;
        };
        let end = match_trailing_unit(chars, k);
        if right_ok(chars, end) {
            out.push((i, end));
        }
    }
    out
}

/// `_NUM\s*(-|to|تا)\s*_NUM([ \t]*units)?` — range/dose range.
fn pat_range(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        let Some(j) = match_num(chars, i) else {
            continue;
        };
        let s = skip_spaces(chars, j);
        let after_sep = if s < chars.len() && chars[s].1 == '-' {
            s + 1
        } else if let Some(end) = unit_literal(chars, s, "to", true) {
            end
        } else if let Some(end) = unit_literal(chars, s, "تا", false) {
            end
        } else {
            continue;
        };
        let t = skip_spaces(chars, after_sep);
        let Some(k) = match_num(chars, t) else {
            continue;
        };
        let end = match_trailing_unit(chars, k);
        if right_ok(chars, end) {
            out.push((i, end));
        }
    }
    out
}

/// `_NUM[ \t]*units([ \t]+(IV|IM|SC|PO))?` — number with unit, optional
/// route suffix (medication dosage). The unit is mandatory here.
fn pat_number_with_unit(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        let Some(j) = match_num(chars, i) else {
            continue;
        };
        let s = skip_spaces(chars, j);
        let Some(u) = match_unit(chars, s, false) else {
            continue;
        };
        let end = match_route(chars, u).unwrap_or(u);
        if right_ok(chars, end) {
            out.push((i, end));
        }
    }
    out
}

/// Spec extension: `_NUM[ \t]*time-unit` ("8 ساعت", "3 هفته").
fn pat_number_with_time_unit(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        let Some(j) = match_num(chars, i) else {
            continue;
        };
        let s = skip_spaces(chars, j);
        let Some(u) = match_unit(chars, s, true) else {
            continue;
        };
        if right_ok(chars, u) {
            out.push((i, u));
        }
    }
    out
}

/// `_NUM[ \t]*%` — percentage / SpO2.
fn pat_percent(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        let Some(j) = match_num(chars, i) else {
            continue;
        };
        let s = skip_spaces(chars, j);
        if s < chars.len() && chars[s].1 == '%' && right_ok(chars, s + 1) {
            out.push((i, s + 1));
        }
    }
    out
}

/// Spec extension: medication frequency codes as whole tokens
/// (`q8h`, `q12h`, `BID`, `TID`, `QID`, `QOD`, `QD`, `PRN`, `STAT`).
fn pat_frequency_code(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let word_char = |c: char| c.is_alphanumeric() || c == PERSIAN_ZWNJ || c == '\u{200d}';
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if i > 0 && word_char(chars[i - 1].1) {
            continue;
        }
        let mut end = None;
        if chars[i].1.eq_ignore_ascii_case(&'q') {
            let mut j = i + 1;
            let mut digits = 0;
            while j < chars.len() && is_digit(chars[j].1) {
                j += 1;
                digits += 1;
            }
            if digits > 0 && j < chars.len() {
                let suffix = chars[j].1.to_ascii_lowercase();
                if matches!(suffix, 'h' | 'd' | 'w') {
                    end = Some(j + 1);
                }
            }
        }
        if end.is_none() {
            for token in ["BID", "TID", "QID", "QOD", "QD", "PRN", "STAT"] {
                if let Some(j) = unit_literal(chars, i, token, true) {
                    end = Some(j);
                    break;
                }
            }
        }
        if let Some(end) = end {
            if end < chars.len() && word_char(chars[end].1) {
                continue;
            }
            out.push((i, end));
        }
    }
    out
}

/// `_NUM` with guards — fallback.
fn pat_bare_number(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..chars.len() {
        if !left_ok(chars, i) {
            continue;
        }
        if let Some(j) = match_num(chars, i) {
            if right_ok(chars, j) {
                out.push((i, j));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans_text(text: &str) -> Vec<String> {
        find_numeric_spans(text)
            .into_iter()
            .map(|s| text[s.start..s.end].to_string())
            .collect()
    }

    #[test]
    fn bare_numbers_and_percent() {
        assert_eq!(spans_text("42"), ["42"]);
        assert_eq!(spans_text("98%"), ["98%"]);
        assert_eq!(spans_text("7.2%"), ["7.2%"]);
    }

    #[test]
    fn letter_glued_numbers_still_protect() {
        assert_eq!(spans_text("CO2"), ["2"]);
        assert_eq!(spans_text("BP120/80"), ["120/80"]);
        assert_eq!(spans_text("دکستروز5 درصد"), ["5 درصد"]);
    }

    #[test]
    fn blood_pressure_and_spo2() {
        assert_eq!(spans_text("فشار خون 120/80 mmHg"), ["120/80 mmHg"]);
        assert_eq!(spans_text("SpO2 98%"), ["2", "98%"]);
        assert_eq!(spans_text("140 روی 90"), ["140 روی 90"]);
    }

    #[test]
    fn dose_with_route_and_ranges() {
        assert_eq!(spans_text("500 mg IV"), ["500 mg IV"]);
        assert_eq!(spans_text("5 - 10 mg"), ["5 - 10 mg"]);
        assert_eq!(spans_text("3-4 بار"), ["3-4"]);
    }
}
