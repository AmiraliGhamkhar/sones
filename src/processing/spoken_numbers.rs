//! Spoken decimal numbers → written decimals.
//!
//! Persian speakers dictate `38.5` as «۳۸ ممیز پنج دهم» ("38 point five
//! tenths") and `11.25` as «۱۱ ممیز بیست و پنج صدم». The recognizer writes
//! the integer part as digits but leaves the rest as words, so the value
//! a clinician sees is split across four tokens. This stage joins exactly
//! that shape back into one decimal number.
//!
//! The rule is deliberately narrow and fails closed: it only fires when
//! every token parses (digits, «ممیز», a Persian number word or digits,
//! and an optional «دهم/صدم/هزارم» that agrees with the value's size).
//! Anything else is left unchanged, so the text is never made *less*
//! accurate than what was recognized.

use crate::processing::DigitStyle;

const POINT: &str = "ممیز";

/// «ممیز» and the spelling the recognizer often produces for it.
fn is_point(token: &str) -> bool {
    matches!(token, "ممیز" | "مومیز")
}

fn is_number_token(token: &str) -> bool {
    ascii_digits(token).is_some() || unit_word(token).is_some() || token == "و"
}

fn unit_word(word: &str) -> Option<u32> {
    Some(match word {
        "صفر" => 0,
        "یک" => 1,
        "دو" => 2,
        "سه" => 3,
        "چهار" => 4,
        "پنج" => 5,
        "شش" | "شیش" => 6,
        "هفت" => 7,
        "هشت" => 8,
        "نه" => 9,
        "ده" => 10,
        "یازده" => 11,
        "دوازده" => 12,
        "سیزده" => 13,
        "چهارده" => 14,
        "پانزده" | "پونزده" => 15,
        "شانزده" | "شونزده" => 16,
        "هفده" | "هیفده" => 17,
        "هجده" | "هیجده" => 18,
        "نوزده" => 19,
        "بیست" => 20,
        "سی" => 30,
        "چهل" => 40,
        "پنجاه" => 50,
        "شصت" => 60,
        "هفتاد" => 70,
        "هشتاد" => 80,
        "نود" => 90,
        "صد" | "یکصد" => 100,
        "دویست" => 200,
        "سیصد" => 300,
        "چهارصد" => 400,
        "پانصد" | "پونصد" => 500,
        "ششصد" => 600,
        "هفتصد" => 700,
        "هشتصد" => 800,
        "نهصد" => 900,
        _ => return None,
    })
}

fn ascii_digits(token: &str) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    token
        .chars()
        .map(|c| match c {
            '0'..='9' => Some(c),
            '\u{06F0}'..='\u{06F9}' => char::from_u32('0' as u32 + (c as u32 - 0x06F0)),
            _ => None,
        })
        .collect()
}

/// Parse Persian number words joined by «و» (e.g. «بیست و پنج»), 0..=999.
/// Each part must be strictly smaller than the one before (hundreds, then
/// tens, then units), so ambiguous sequences such as «پنج و بیست» fail.
fn parse_words(tokens: &[&str]) -> Option<u32> {
    let mut total = 0u32;
    let mut last: Option<u32> = None;
    let mut expect_number = true;
    for token in tokens {
        if expect_number {
            let value = unit_word(token)?;
            if let Some(prev) = last {
                // Next part must be a smaller order of magnitude.
                let ok = match prev {
                    100..=900 => value < 100,
                    20..=90 => value < 10 && value > 0,
                    _ => false,
                };
                if !ok {
                    return None;
                }
            }
            total += value;
            last = Some(value);
            expect_number = false;
        } else if *token == "و" {
            expect_number = true;
        } else {
            return None;
        }
    }
    (!expect_number && total < 1000).then_some(total)
}

fn denominator_digits(word: &str) -> Option<usize> {
    match word {
        "دهم" => Some(1),
        "صدم" => Some(2),
        "هزارم" => Some(3),
        _ => None,
    }
}

fn styled(digits: &str, style: DigitStyle) -> String {
    match style {
        DigitStyle::Persian => digits
            .chars()
            .map(|c| match c {
                '0'..='9' => char::from_u32(0x06F0 + (c as u32 - '0' as u32)).unwrap_or(c),
                _ => c,
            })
            .collect(),
        _ => digits.to_string(),
    }
}

/// Split trailing sentence punctuation off a token: `("دهم", ".")`.
fn split_punct(token: &str) -> (&str, &str) {
    let core = token.trim_end_matches(['.', '،', ',', '؛', ';', ':', '!', '?', '؟', ')']);
    (core, &token[core.len()..])
}

/// Try to read a spoken decimal starting at `tokens[i]` (the integer part).
/// Returns the written number (with any trailing punctuation of its last
/// token) and how many tokens it consumed.
fn decimal_at(tokens: &[&str], i: usize, style: DigitStyle) -> Option<(String, usize)> {
    // The integer part must not continue a number that started earlier:
    // in «۳۰ و هشت ممیز پنج» the value is ambiguous, so nothing is joined.
    if i > 0 && is_number_token(tokens[i - 1]) {
        return None;
    }
    // Integer part: digits («۳۸») or number words («یک», «سی و هشت»).
    let (int, int_len) = match ascii_digits(tokens.get(i)?) {
        Some(digits) => (digits, 1),
        None => {
            let mut end = i;
            while end < tokens.len() && (unit_word(tokens[end]).is_some() || tokens[end] == "و") {
                end += 1;
            }
            let value = parse_words(&tokens[i..end])?;
            (value.to_string(), end - i)
        }
    };
    if !is_point(tokens.get(i + int_len)?) {
        return None;
    }
    let base = int_len + 1;
    let rest = &tokens[i + base..];
    let first = rest.first().map(|t| split_punct(t))?;
    // Fraction as digits: «۳۸ ممیز ۵ (دهم)».
    if let Some(frac) = ascii_digits(first.0) {
        if first.1.is_empty() {
            if let Some((den, tail)) = rest.get(1).map(|t| split_punct(t)) {
                if let Some(places) = denominator_digits(den) {
                    if frac.len() > places {
                        return None;
                    }
                    let padded = format!("{frac:0>places$}");
                    return Some((styled(&format!("{int}.{padded}"), style) + tail, base + 2));
                }
            }
        }
        return Some((styled(&format!("{int}.{frac}"), style) + first.1, base + 1));
    }
    // Fraction as words, ending at a denominator, at punctuation, or at the
    // first token that is not part of the number.
    let mut end = 0;
    let mut tail = "";
    while end < rest.len() {
        let (core, punct) = split_punct(rest[end]);
        if unit_word(core).is_none() && core != "و" {
            break;
        }
        end += 1;
        if !punct.is_empty() {
            tail = punct;
            break;
        }
    }
    let words: Vec<&str> = rest[..end].iter().map(|t| split_punct(t).0).collect();
    // Never swallow a trailing «و» (it belongs to the sentence).
    let mut n = words.len();
    while n > 0 && words[n - 1] == "و" {
        n -= 1;
        tail = "";
    }
    if n == 0 {
        return None;
    }
    let value = parse_words(&words[..n])?;
    let denominator = if tail.is_empty() {
        rest.get(n).map(|t| split_punct(t))
    } else {
        None
    };
    match denominator.and_then(|(den, punct)| denominator_digits(den).map(|p| (p, punct))) {
        Some((places, punct)) => {
            let frac = value.to_string();
            if value == 0 || frac.len() > places {
                return None;
            }
            let padded = format!("{frac:0>places$}");
            Some((
                styled(&format!("{int}.{padded}"), style) + punct,
                base + n + 1,
            ))
        }
        None => Some((styled(&format!("{int}.{value}"), style) + tail, base + n)),
    }
}

/// Join spoken decimals into written ones. Text without «ممیز» is returned
/// unchanged; `DigitStyle::Keep` disables the stage.
pub fn join_spoken_decimals(text: &str, style: DigitStyle) -> String {
    if style == DigitStyle::Keep || !(text.contains(POINT) || text.contains("مومیز")) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let tokens: Vec<&str> = line.split(' ').collect();
        let mut pieces: Vec<String> = Vec::with_capacity(tokens.len());
        let mut i = 0;
        while i < tokens.len() {
            if let Some((number, used)) = decimal_at(&tokens, i, style) {
                pieces.push(number);
                i += used;
            } else {
                pieces.push(tokens[i].to_string());
                i += 1;
            }
        }
        out.push_str(&pieces.join(" "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j(text: &str) -> String {
        join_spoken_decimals(text, DigitStyle::Ascii)
    }

    #[test]
    fn joins_tenths_hundredths_and_thousandths() {
        assert_eq!(j("دمای بدن 38 ممیز پنج دهم درجه"), "دمای بدن 38.5 درجه");
        assert_eq!(j("هموگلوبین 11 ممیز دو دهم گرم"), "هموگلوبین 11.2 گرم");
        assert_eq!(j("کراتینین 1 ممیز بیست و پنج صدم"), "کراتینین 1.25");
        assert_eq!(j("دوز 0 ممیز پنج صدم میلی‌گرم"), "دوز 0.05 میلی‌گرم");
        assert_eq!(j("0 ممیز صد و بیست و پنج هزارم"), "0.125");
    }

    #[test]
    fn digit_fractions_and_missing_denominator() {
        assert_eq!(j("دما 38 ممیز 5 است"), "دما 38.5 است");
        assert_eq!(j("دما 38 ممیز 5 دهم است"), "دما 38.5 است");
        assert_eq!(j("pH 7 ممیز سی و پنج است"), "pH 7.35 است");
        assert_eq!(j("۳۸ ممیز پنج دهم"), "38.5");
    }

    #[test]
    fn persian_digit_style_keeps_persian_glyphs() {
        assert_eq!(
            join_spoken_decimals("۳۸ ممیز پنج دهم", DigitStyle::Persian),
            "۳۸.۵"
        );
        assert_eq!(
            join_spoken_decimals("38 ممیز پنج دهم", DigitStyle::Keep),
            "38 ممیز پنج دهم"
        );
    }

    #[test]
    fn fails_closed_on_anything_ambiguous() {
        // Fraction too large for its denominator: leave it alone.
        assert_eq!(j("38 ممیز پانزده دهم"), "38 ممیز پانزده دهم");
        assert_eq!(j("38 ممیز 15 دهم"), "38 ممیز 15 دهم");
        // Out-of-order words.
        assert_eq!(j("38 ممیز پنج و بیست"), "38 ممیز پنج و بیست");
        // An integer that continues an earlier number is ambiguous.
        assert_eq!(
            j("دما ۳۰ و هشت مومیز پنج دهم"),
            "دما ۳۰ و هشت مومیز پنج دهم"
        );
        assert_eq!(j("دما 30 و 8 ممیز 5"), "دما 30 و 8 ممیز 5");
        // «ممیز» with nothing numeric after it.
        assert_eq!(j("38 ممیز است"), "38 ممیز است");
        // A trailing conjunction stays in the sentence.
        assert_eq!(j("38 ممیز پنج و بیمار"), "38.5 و بیمار");
        // Zero tenths is not a meaningful dictation: keep words.
        assert_eq!(j("38 ممیز صفر دهم"), "38 ممیز صفر دهم");
        assert_eq!(j("بدون عدد"), "بدون عدد");
    }

    #[test]
    fn trailing_punctuation_is_kept_and_never_strands_a_denominator() {
        assert_eq!(j("دمای بدن 38 ممیز پنج دهم."), "دمای بدن 38.5.");
        assert_eq!(j("دما 38 ممیز پنج، نبض 90"), "دما 38.5، نبض 90");
        assert_eq!(j("دما 38 ممیز 5."), "دما 38.5.");
        assert_eq!(j("دما 38 ممیز 5 دهم؛ خوب"), "دما 38.5؛ خوب");
    }

    #[test]
    fn word_integers_and_the_recognizer_spelling_of_point() {
        assert_eq!(
            j("کراتینین یک مومیز چهار دهم میلی‌گرم"),
            "کراتینین 1.4 میلی‌گرم"
        );
        assert_eq!(j("دما سی و هشت ممیز پنج دهم"), "دما 38.5");
        assert_eq!(j("درصد هفت مومیز دو دهم."), "درصد 7.2.");
        assert_eq!(j("صفر ممیز پنج میلی‌گرم"), "0.5 میلی‌گرم");
    }

    #[test]
    fn several_numbers_and_lines() {
        assert_eq!(
            j("Hb 11 ممیز دو دهم و Cr 1 ممیز چهار دهم\nT 38 ممیز پنج"),
            "Hb 11.2 و Cr 1.4\nT 38.5"
        );
    }
}
