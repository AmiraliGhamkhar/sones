//! Unicode, whitespace, ZWNJ and punctuation normalization.
//!
//! Ported from the reference implementation
//! (<https://github.com/AmiraliGhamkhar/deepgram-fa-speech> @ `95c36d6c`,
//! `medical_stt/processing/normalize.py`) with one documented extension:
//! the digit glyph style is configurable ([`DigitStyle`]) instead of always
//! folding to ASCII digits.
//!
//! The stage is deterministic and idempotent for every input: each step is a
//! pure glyph-level rewrite, and the pipeline test suite pins idempotence
//! over the medical regression corpus crossed with punctuation and ZWNJ
//! variants. Nothing here ever infers clinical meaning.

use unicode_normalization::UnicodeNormalization;

/// How digit and separator glyphs are canonicalized.
///
/// The reference implementation always folds Persian/Arabic-Indic digits to
/// ASCII; that remains the default ([`DigitStyle::Ascii`]) because the
/// clinical number rules in [`super::numbers`] and the digit-run validation in
/// [`super::terminology`] were verified against ASCII-digit targets. The
/// product requirement for configurable Persian/Latin digit handling is met
/// by the other two variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DigitStyle {
    /// Persian/Arabic-Indic digit glyphs become ASCII `0-9`; Arabic decimal
    /// separators become ASCII `. , % /` (value-preserving).
    #[default]
    Ascii,
    /// ASCII and Arabic-Indic digits become Persian `۰-۹`; Arabic decimal
    /// separators still become ASCII (so numeric patterns stay uniform).
    Persian,
    /// Digit and separator glyphs pass through untouched.
    Keep,
}

/// Options for [`normalize_with`].
#[derive(Debug, Clone, Copy, Default)]
pub struct NormalizeOptions {
    /// Digit/separator glyph policy.
    pub digits: DigitStyle,
}

/// Normalize with the default options ([`DigitStyle::Ascii`]).
pub fn normalize(text: &str) -> String {
    normalize_with(text, &NormalizeOptions::default())
}

/// Normalize `text`: NFKC → Arabic-to-Persian letterforms → digit glyphs →
/// ZWNJ cleanup → whitespace runs → punctuation spacing → edge trim.
pub fn normalize_with(text: &str, options: &NormalizeOptions) -> String {
    // 1) NFKC: compatibility canonicalization (Arabic presentation forms,
    //    unit glyphs such as ㎡, superscripts, fractions ½ -> 1⁄2). Matches
    //    the reference `unicodedata.normalize("NFKC", text)`.
    let mut out: String = text.nfkc().collect();

    // 2) Arabic -> Persian letterforms.
    out = out.chars().map(arabic_to_persian).collect();

    // 3) Digit and separator glyphs.
    out = out
        .chars()
        .map(|ch| digit_glyph(ch, options.digits))
        .collect();

    // 4) ZWNJ/ZWJ cleanup (see module docs of each helper).
    out = collapse_duplicate_zwnj(&out);
    out = zwnj_spaced_both_sides_to_space(&out);
    out = strip_zwnj_before_space_or_end(&out);
    out = strip_zwnj_after_space(&out);
    out = strip_leading_zwnj(&out);
    out = out.replace('\u{200d}', "");

    // 5) Whitespace runs (line count is preserved: only 3+ newlines collapse).
    out = collapse_whitespace_runs(&out);

    // 5b) Spoken decimals («۳۸ ممیز پنج دهم» -> 38.5); fails closed.
    out = crate::processing::spoken_numbers::join_spoken_decimals(&out, options.digits);
    // 5c) Spoken integers, halves, «و … دهم» decimals («۵۰ و هشت» -> 58,
    //     «۳۷ و نیم» -> 37.5, «شش واحد» -> 6 واحد); fails closed.
    out = crate::processing::spoken_numbers::join_spoken_integers(&out, options.digits);

    // 6) Punctuation spacing (skipped around digit contexts).
    out = fix_punctuation_spacing(&out);

    // 7) Trim plain spaces (never newlines) and stray edge ZWNJ.
    out.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\u{0c}' | '\u{200c}'))
        .to_string()
}

/// Maps the Arabic letterforms dictated by sloppy ASR output to their
/// canonical Persian shapes.
fn arabic_to_persian(ch: char) -> char {
    match ch {
        '\u{064A}' => '\u{06CC}', // ي -> ی (Arabic yeh -> Farsi yeh)
        '\u{0643}' => '\u{06A9}', // ك -> ک (Arabic kaf -> Keheh)
        '\u{0629}' => '\u{0647}', // ة -> ه (teh marbuta -> heh)
        '\u{0624}' => '\u{0648}', // ؤ -> و
        '\u{0625}' | '\u{0623}' | '\u{0671}' => '\u{0627}', // إ أ ٱ -> ا
        '\u{06C0}' => '\u{0647}', // ۀ -> ه (heh with yeh above -> heh)
        _ => ch,
    }
}

/// Digit/separator glyph policy. Value-preserving in every variant.
fn digit_glyph(ch: char, style: DigitStyle) -> char {
    match style {
        DigitStyle::Keep => ch,
        DigitStyle::Ascii => match ch {
            '\u{06F0}'..='\u{06F9}' => (b'0' + (ch as u32 - 0x06F0) as u8) as char, // Persian
            '\u{0660}'..='\u{0669}' => (b'0' + (ch as u32 - 0x0660) as u8) as char, // Arabic-Indic
            '\u{066B}' => '.', // ٫ -> .   (Arabic decimal separator)
            '\u{066C}' => ',', // ٬ -> ,   (Arabic thousands separator)
            '\u{066A}' => '%', // ٪ -> %   (Arabic percent sign)
            '\u{2044}' => '/', // ⁄ -> /   (fraction slash)
            _ => ch,
        },
        DigitStyle::Persian => match ch {
            '0'..='9' => char::from_u32(0x06F0 + (ch as u32 - '0' as u32)).unwrap(),
            '\u{0660}'..='\u{0669}' => char::from_u32(0x06F0 + (ch as u32 - 0x0660)).unwrap(),
            '\u{066B}' => '.',
            '\u{066C}' => ',',
            '\u{066A}' => '%',
            '\u{2044}' => '/',
            _ => ch,
        },
    }
}

/// `ZWNJ{2,}` -> single ZWNJ. Joiners never accumulate.
fn collapse_duplicate_zwnj(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_zwnj = false;
    for ch in text.chars() {
        if ch == '\u{200c}' {
            if !last_zwnj {
                out.push(ch);
            }
            last_zwnj = true;
        } else {
            out.push(ch);
            last_zwnj = false;
        }
    }
    out
}

/// `[ \t]+ZWNJ[ \t]+` -> " " (reference `_ZWNJ_BOTH_SIDES_SPACED_RE`).
fn zwnj_spaced_both_sides_to_space(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\u{200c}' && i > 0 && matches!(chars[i - 1], ' ' | '\t') {
            // Walk back over the space run and the run after the ZWNJ.
            let mut start = i - 1;
            while start > 0 && matches!(chars[start - 1], ' ' | '\t') {
                start -= 1;
            }
            let mut end = i + 1;
            while end < chars.len() && matches!(chars[end], ' ' | '\t') {
                end += 1;
            }
            if end > i + 1 {
                // The trailing spaces already emitted must be rolled back.
                while matches!(out.chars().next_back(), Some(' ') | Some('\t')) {
                    out.pop();
                }
                out.push(' ');
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `ZWNJ(?=\s|$)` -> "" (reference `_ZWNJ_BEFORE_SPACE_RE`). Removes joiners
/// that sit before any whitespace or the end of input.
fn strip_zwnj_before_space_or_end(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &ch) in chars.iter().enumerate() {
        if ch == '\u{200c}' && chars.get(i + 1).is_none_or(|c| c.is_whitespace()) {
            continue;
        }
        out.push(ch);
    }
    out
}

/// `(?<=\s)ZWNJ` -> "" (reference `_ZWNJ_AFTER_SPACE_RE`).
fn strip_zwnj_after_space(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_ws = false;
    for ch in text.chars() {
        if ch == '\u{200c}' && prev_ws {
            continue;
        }
        out.push(ch);
        prev_ws = ch.is_whitespace();
    }
    out
}

/// `^ZWNJ` -> "" (reference `_ZWNJ_LEADING_RE`).
fn strip_leading_zwnj(text: &str) -> String {
    text.strip_prefix('\u{200c}').unwrap_or(text).to_string()
}

/// `[ \t\r\f\v]{2,}` -> " " and `\n{3,}` -> "\n\n" (reference
/// `_WHITESPACE_RUN_RE` / `_NEWLINE_RUN_RE`). Single space-like characters
/// pass through unchanged, and newlines are never converted to spaces.
fn collapse_whitespace_runs(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if matches!(ch, ' ' | '\t' | '\r' | '\u{0c}' | '\u{0b}') {
            let start = i;
            while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\r' | '\u{0c}' | '\u{0b}') {
                i += 1;
            }
            if i - start >= 2 {
                out.push(' ');
            } else {
                out.push(ch);
            }
        } else if ch == '\n' {
            let start = i;
            while i < chars.len() && chars[i] == '\n' {
                i += 1;
            }
            let run = i - start;
            if run >= 3 {
                out.push('\n');
                out.push('\n');
            } else {
                for _ in 0..run {
                    out.push('\n');
                }
            }
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

/// No space before `،؛؟!,;:`, exactly one space after `،؛؟!,;` — skipped
/// when a digit touches either side or a digit sits beyond the spaces on
/// both sides ("10 : 00" is left alone; "تعداد : 3" is tightened). `/ . -`
/// are excluded from these rules entirely (doses, dates and ranges).
fn fix_punctuation_spacing(text: &str) -> String {
    const NO_SPACE_BEFORE: &[char] = &['،', '؛', '؟', '!', ',', ';', ':'];
    const SPACE_AFTER: &[char] = &['،', '؛', '؟', '!', ',', ';'];
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &ch) in chars.iter().enumerate() {
        if NO_SPACE_BEFORE.contains(&ch) && !looks_numeric_context(&chars, i) {
            while out.ends_with(' ') {
                out.pop();
            }
        }
        out.push(ch);
        if SPACE_AFTER.contains(&ch) {
            let next = chars.get(i + 1).copied();
            let blocked =
                matches!(next, Some(' ') | Some('\n') | Some('\u{200c}')) || next.is_none();
            if !blocked && !looks_numeric_context(&chars, i) {
                out.push(' ');
            }
        }
    }
    out
}

/// True when the punctuation at `index` belongs to a number expression:
/// a digit touches it immediately, or a digit sits beyond the plain spaces
/// on BOTH sides (reference `_looks_numeric_context`).
fn looks_numeric_context(chars: &[char], index: usize) -> bool {
    if index > 0 && chars[index - 1].is_numeric() {
        return true;
    }
    if index + 1 < chars.len() && chars[index + 1].is_numeric() {
        return true;
    }
    match (
        nearest_non_space(chars, index, -1),
        nearest_non_space(chars, index, 1),
    ) {
        (Some(l), Some(r)) => l.is_numeric() && r.is_numeric(),
        _ => false,
    }
}

/// Nearest non-plain-space character walking from `index` in `direction`
/// (reference `_nearest_non_space`; plain spaces only).
fn nearest_non_space(chars: &[char], index: usize, direction: i32) -> Option<char> {
    let mut i = index as i32 + direction;
    while (0..chars.len() as i32).contains(&i) {
        let ch = chars[i as usize];
        if ch != ' ' {
            return Some(ch);
        }
        i += direction;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digit_styles_map_value_preserving() {
        assert_eq!(normalize("۱۴۰"), "140");
        assert_eq!(
            normalize_with(
                "140",
                &NormalizeOptions {
                    digits: DigitStyle::Persian
                }
            ),
            "\u{06F1}\u{06F4}\u{06F0}"
        );
        assert_eq!(
            normalize_with(
                "۱۴۰",
                &NormalizeOptions {
                    digits: DigitStyle::Keep
                }
            ),
            "\u{06F1}\u{06F4}\u{06F0}"
        );
        // Arabic-Indic digits fold to the Persian glyphs under Persian style.
        assert_eq!(
            normalize_with(
                "\u{0661}\u{0662}",
                &NormalizeOptions {
                    digits: DigitStyle::Persian
                }
            ),
            "\u{06F1}\u{06F2}"
        );
    }

    #[test]
    fn zwnj_preserved_in_compound() {
        let text = "می\u{200c}خواهم";
        assert_eq!(normalize(text), text);
    }

    #[test]
    fn decimal_separator_and_percent_glyphs_are_value_preserving() {
        assert_eq!(normalize("۷٫۲ mmol/l"), "7.2 mmol/l");
        assert_eq!(normalize("۹۸٪ SpO2"), "98% SpO2");
        assert_eq!(normalize("7٫2"), "7.2");
    }

    #[test]
    fn spacing_is_tightened_and_line_count_is_preserved() {
        let text = "خط اول  \n\n\n  خط دوم";
        assert_eq!(normalize(text), "خط اول \n\n خط دوم");
    }

    #[test]
    fn duplicated_zwnj_and_joiners_are_cleaned() {
        assert_eq!(normalize("خانه\u{200c}\u{200c}ی"), "خانه\u{200c}ی");
        assert_eq!(normalize("ک\u{200d}لمه"), "کلمه");
        assert_eq!(normalize("\u{200c}کلمه"), "کلمه");
        assert_eq!(normalize("کلمه\u{200c} "), "کلمه");
    }

    #[test]
    fn zwnj_cleanup_never_joins_separate_lines() {
        for text in [
            "خط اول\n\u{200c}\nخط دوم",
            "خط اول\n \u{200c} \nخط دوم",
            "خط اول\t\u{200c}\nخط دوم",
        ] {
            let out = normalize(text);
            assert_eq!(
                out.matches('\n').count(),
                text.matches('\n').count(),
                "{text:?}"
            );
            assert!(
                out.split('\n').next().unwrap().starts_with("خط اول"),
                "{text:?}"
            );
            assert_eq!(out.split('\n').next_back().unwrap(), "خط دوم", "{text:?}");
        }
    }
}
