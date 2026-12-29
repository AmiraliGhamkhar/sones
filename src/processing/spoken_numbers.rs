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
        "یک" | "یه" => 1,
        "دو" => 2,
        "سه" => 3,
        "چهار" | "چار" => 4,
        "پنج" => 5,
        "شش" | "شیش" => 6,
        "هفت" | "هف" => 7,
        "هشت" | "هش" => 8,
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
        "چهارصد" | "چارصد" => 400,
        "پانصد" | "پونصد" => 500,
        "ششصد" | "شیشصد" => 600,
        "هفتصد" | "هفصد" => 700,
        "هشتصد" | "هشصد" => 800,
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

// ---------------------------------------------------------------------------
// Spoken integers, halves and «و … دهم» decimals (v0.3.5).
//
// The recognizer writes most numbers as digits, but real dictation still
// leaves these shapes (TTS probe and the first real Windows test):
//
// * «۵۰ و هشت ساله», «۹۰ و ۷ درصد»: tens as digits, units as a word or a
//   second digit → 58, 97;
// * «۳۷ و نیم درجه», «دو و نیم میلی‌گرم»: halves → 37.5, 2.5;
// * «۱۱ و دو دهم»: a decimal said with «و» instead of «ممیز» → 11.2;
// * «شش واحد», «پنج میلی‌گرم»: small numbers left as words before a dose
//   unit → 6, 5 (time units excluded: «هر دو ساعت» is the q2h rule);
// * «صد و بیست روی هشتاد», «هزار و دویست», «ده هزار»: word numbers.
//
// Same rules as the decimals above: an exact conversion only, never a
// guess. Each part of a compound must be a smaller place than the one
// before («پنجاه و هشت», never «پنج و بیست» or «۱۰ و ۳۰»); a time
// («ساعت ۸ و نیم», «۲۰ و ۵ دقیقه») is never joined; a single number word
// is only written as digits right before a clinical unit; the lone word
// «نه» (also "no") is never read as 9; anything else is left as dictated.
// ---------------------------------------------------------------------------

const HALF: &str = "نیم";

fn scale_word(word: &str) -> Option<u64> {
    match word {
        "هزار" => Some(1_000),
        "میلیون" => Some(1_000_000),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Atom {
    /// A value below 1000 (or a digit run): value, said as a word.
    Value(u64, bool),
    /// «هزار», «میلیون».
    Scale(u64),
}

fn atom(token: &str) -> Option<Atom> {
    if let Some(digits) = ascii_digits(token) {
        if digits.len() > 7 || (digits.len() > 1 && digits.starts_with('0')) {
            return None;
        }
        return digits.parse().ok().map(|v| Atom::Value(v, false));
    }
    if let Some(v) = unit_word(token) {
        return Some(Atom::Value(u64::from(v), true));
    }
    scale_word(token).map(Atom::Scale)
}

/// May `next` be added to the running group `cur` («پنجاه» + «هشت»)?
/// `next` must fill a smaller place than the lowest one `cur` has: 50 + 8,
/// 100 + 20, 120 + 5, 1400 + 2; never 10 + 30, 5 + 20 or 10 + 5 (a teen is
/// one word, so «۱۰ و ۵» is not 15).
fn can_add(cur: u64, next: u64) -> bool {
    if cur == 0 {
        return true;
    }
    if next == 0 || cur < 20 {
        return false;
    }
    let mut place = 1u64;
    while cur.is_multiple_of(place * 10) {
        place *= 10;
    }
    next < place
}

/// Tokens from `from` that spell a fraction ending in «دهم/صدم/هزارم»:
/// (digits of the fraction, places, tokens used, trailing punctuation).
fn fraction_at<'a>(tokens: &[&'a str], from: usize) -> Option<(String, usize, usize, &'a str)> {
    let mut end = from;
    while end < tokens.len() {
        let (core, punct) = split_punct(tokens[end]);
        if !punct.is_empty()
            || !(unit_word(core).is_some() || core == "و" || ascii_digits(core).is_some())
        {
            break;
        }
        end += 1;
    }
    let (den, punct) = split_punct(tokens.get(end)?);
    let places = denominator_digits(den)?;
    let run = &tokens[from..end];
    let frac = match run {
        [one] if ascii_digits(one).is_some() => ascii_digits(one)?,
        _ => parse_words(run)?.to_string(),
    };
    if frac.chars().all(|c| c == '0') || frac.len() > places {
        return None;
    }
    Some((format!("{frac:0>places$}"), places, end + 1 - from, punct))
}

struct Spoken<'a> {
    written: String,
    used: usize,
    /// Number of number parts (atoms) read.
    atoms: usize,
    /// A «و نیم» or «و … دهم» suffix was read.
    suffix: bool,
    /// The first atom was the word «نه».
    starts_with_na: bool,
    /// The first atom was the word «سی».
    starts_with_si: bool,
    any_word: bool,
    punct: &'a str,
}

fn spoken_at<'a>(tokens: &[&'a str], i: usize) -> Option<Spoken<'a>> {
    let mut total = 0u64;
    let mut cur = 0u64;
    let mut last_scale: Option<u64> = None;
    let mut atoms = 0usize;
    let mut any_word = false;
    let mut first_word: Option<u64> = None;
    let mut j = i;
    let mut punct = "";
    loop {
        let (core, p) = split_punct(tokens.get(j)?);
        let a = atom(core)?;
        match a {
            Atom::Scale(s) => {
                if (cur == 0 && atoms > 0) || last_scale.is_some_and(|l| s >= l) {
                    return None;
                }
                total += cur.max(1) * s;
                cur = 0;
                last_scale = Some(s);
            }
            Atom::Value(v, word) => {
                if atoms > 0 && (!can_add(cur, v) || last_scale.is_some_and(|s| v >= s)) {
                    return None;
                }
                if atoms == 0 && word {
                    first_word = Some(v);
                }
                any_word |= word;
                cur += v;
            }
        }
        atoms += 1;
        j += 1;
        if !p.is_empty() {
            punct = p;
            break;
        }
        // Continue with a scale word («ده هزار») or «و» + the next part.
        let next = tokens.get(j).map(|t| split_punct(t).0);
        if let Some(Atom::Scale(s)) = next.and_then(atom) {
            if !matches!(a, Atom::Scale(_)) && last_scale.is_none_or(|l| s < l) {
                continue;
            }
            break;
        }
        if next != Some("و") {
            break;
        }
        // «و دو دهم» is a fraction, not the next part.
        if fraction_at(tokens, j + 1).is_some() {
            break;
        }
        match tokens.get(j + 1).map(|t| split_punct(t).0).and_then(atom) {
            Some(Atom::Value(v, _))
                if can_add(cur, v) && last_scale.is_none_or(|s| v < s) && cur + v > 0 =>
            {
                j += 1;
            }
            _ => break,
        }
    }
    let mut value = (total + cur).to_string();
    let mut suffix = false;
    if punct.is_empty() && tokens.get(j).copied() == Some("و") {
        if let Some((frac, _, used, p)) = fraction_at(tokens, j + 1) {
            value = format!("{value}.{frac}");
            j += 1 + used;
            punct = p;
            suffix = true;
        } else if let Some((core, p)) = tokens.get(j + 1).map(|t| split_punct(t))
            && core == HALF
            && total + cur < 1000
        {
            value.push_str(".5");
            j += 2;
            punct = p;
            suffix = true;
        }
    }
    Some(Spoken {
        written: value,
        used: j - i,
        atoms,
        suffix,
        starts_with_na: first_word == Some(9) && tokens[i].starts_with('ن'),
        starts_with_si: first_word == Some(30),
        any_word,
        punct,
    })
}

/// Units that let a lone number word («شش واحد») be written as digits.
/// Time units never count: a narrative «سه روز است» stays in words, and
/// «هر دو ساعت» / «هر سه ساعت» are frequency rules (q2h, q3h) of the
/// terminology stage that need the words.
fn unit_follows(tokens: &[&str], at: usize) -> bool {
    if at >= tokens.len() {
        return false;
    }
    let rest = tokens[at..].join(" ");
    match crate::processing::units::match_unit_at(&rest, 0) {
        Some(("min" | "h" | "d" | "wk" | "mo", _)) => false,
        Some(_) => true,
        None => false,
    }
}

/// A lone number word on either side of a spoken ratio with a number on
/// the other side: «۱۲۰ روی هشتاد», «نود روی ۶۰» (blood pressure).
fn in_ratio(tokens: &[&str], i: usize, used: usize) -> bool {
    let is_ruy = |k: usize| tokens.get(k).is_some_and(|t| *t == "روی");
    let number = |k: usize| {
        tokens
            .get(k)
            .is_some_and(|t| atom(split_punct(t).0).is_some_and(|a| matches!(a, Atom::Value(..))))
    };
    (i >= 2 && is_ruy(i - 1) && number(i - 2)) || (is_ruy(i + used) && number(i + used + 1))
}

fn is_number_atom(token: &str) -> bool {
    atom(split_punct(token).0).is_some()
}

/// Write spoken integers, halves and «و … دهم» decimals as digits (see the
/// section comment). `DigitStyle::Keep` disables the stage.
pub fn join_spoken_integers(text: &str, style: DigitStyle) -> String {
    if style == DigitStyle::Keep {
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
            if let Some(written) = rewrite_at(&tokens, i) {
                pieces.push(styled(&written.0, style) + written.2);
                i += written.1;
            } else {
                pieces.push(tokens[i].to_string());
                i += 1;
            }
        }
        out.push_str(&pieces.join(" "));
    }
    out
}

fn rewrite_at<'a>(tokens: &[&'a str], i: usize) -> Option<(String, usize, &'a str)> {
    // Never start inside a number, a decimal or a time.
    if i > 0 && (is_number_atom(tokens[i - 1]) || is_point(split_punct(tokens[i - 1]).0)) {
        return None;
    }
    let near = |k: usize| {
        i >= k && split_punct(tokens[i - k]).0 == "ساعت" && split_punct(tokens[i - k]).1.is_empty()
    };
    if near(1) || near(2) {
        return None;
    }
    let s = spoken_at(tokens, i)?;
    let after = tokens.get(i + s.used).map(|t| split_punct(t).0);
    if s.atoms >= 2 && matches!(after, Some("دقیقه" | "ثانیه")) {
        return None;
    }
    if s.starts_with_na && s.atoms < 2 {
        return None;
    }
    let rewrite = if s.atoms >= 2 || s.suffix {
        true
    } else {
        // A lone number: digits stay as they are; a word only before a unit
        // («سی سی» is the unit cc itself, not 30 cc).
        s.any_word
            && s.punct.is_empty()
            && !(s.starts_with_si && after == Some("سی"))
            && (unit_follows(tokens, i + s.used) || in_ratio(tokens, i, s.used))
    };
    // A compound written with no word and no suffix that is not a join is
    // unchanged anyway; guard the trivial case.
    if !rewrite {
        return None;
    }
    Some((s.written, s.used, s.punct))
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

    fn n(text: &str) -> String {
        join_spoken_integers(
            &join_spoken_decimals(text, DigitStyle::Ascii),
            DigitStyle::Ascii,
        )
    }

    #[test]
    fn integers_from_the_tts_probe_and_the_first_real_test() {
        assert_eq!(n("مددجو آقای 50 و هشت ساله"), "مددجو آقای 58 ساله");
        assert_eq!(n("SpO2 90 و 7 درصد"), "SpO2 97 درصد");
        assert_eq!(n("دمای بدن 37 و نیم درجه است"), "دمای بدن 37.5 درجه است");
        assert_eq!(n("دو و نیم میلی‌گرم مورفین"), "2.5 میلی‌گرم مورفین");
        assert_eq!(n("هموگلوبین 11 و دو دهم است."), "هموگلوبین 11.2 است.");
        assert_eq!(n("انسولین شش واحد تزریق شد"), "انسولین 6 واحد تزریق شد");
        assert_eq!(
            n("آمپول پنج میلی‌گرم هر شش ساعت"),
            "آمپول 5 میلی‌گرم هر شش ساعت"
        );
        assert_eq!(n("هر دو ساعت"), "هر دو ساعت");
        assert_eq!(n("یک و نیم لیتر"), "1.5 لیتر");
        // Colloquial forms.
        assert_eq!(n("یه واحد خون"), "1 واحد خون");
        assert_eq!(n("یه بیمار جدید"), "یه بیمار جدید");
        assert_eq!(n("چار میلی‌گرم"), "4 میلی‌گرم");
        assert_eq!(n("بیست و هف درصد"), "27 درصد");
        assert_eq!(n("هشصد سی سی"), "800 سی سی");
    }

    #[test]
    fn word_numbers_and_thousands() {
        assert_eq!(n("فشار خون صد و بیست روی هشتاد"), "فشار خون 120 روی 80");
        assert_eq!(n("BP نود روی 60"), "BP 90 روی 60");
        assert_eq!(n("سرم هزار و دویست سی‌سی"), "سرم 1200 سی‌سی");
        assert_eq!(n("هپارین ده هزار واحد"), "هپارین 10000 واحد");
        assert_eq!(n("هپارین 10 هزار واحد"), "هپارین 10000 واحد");
        assert_eq!(n("دو هزار و پانصد سی سی"), "2500 سی سی");
        assert_eq!(n("قند خون دویست و سی و پنج"), "قند خون 235");
        assert_eq!(n("صد و 40 روی 90"), "140 روی 90");
        assert_eq!(n("سال 1400 و 2"), "سال 1402");
        assert_eq!(n("بیست و نه درصد"), "29 درصد");
        assert_eq!(n("پنج سی سی"), "5 سی سی");
        assert_eq!(n("صد درصد"), "100 درصد");
    }

    #[test]
    fn times_and_ambiguous_shapes_are_left_alone() {
        // Times.
        assert_eq!(n("ساعت 8 و نیم صبح"), "ساعت 8 و نیم صبح");
        assert_eq!(n("ساعت 10 و 30 دقیقه"), "ساعت 10 و 30 دقیقه");
        assert_eq!(n("در 20 و 5 دقیقه"), "در 20 و 5 دقیقه");
        assert_eq!(n("ساعت هشت و نیم"), "ساعت هشت و نیم");
        // Wrong order or a teen with «و».
        assert_eq!(n("پنج و بیست"), "پنج و بیست");
        assert_eq!(n("10 و 5 روز"), "10 و 5 روز");
        assert_eq!(n("2 و 3 بار"), "2 و 3 بار");
        // A lone word without a unit stays a word; a lone digit is unchanged.
        assert_eq!(
            n("بیمار سه روز است که تب دارد"),
            "بیمار سه روز است که تب دارد"
        );
        assert_eq!(n("یک بیمار جدید"), "یک بیمار جدید");
        assert_eq!(n("سه فرزند دارد"), "سه فرزند دارد");
        // «نه» is also "no".
        assert_eq!(n("نه درد دارد نه تب"), "نه درد دارد نه تب");
        assert_eq!(n("نه میلی‌گرم"), "نه میلی‌گرم");
        assert_eq!(n("بیست و نه سال"), "29 سال");
        // «سی سی» alone is the unit cc.
        assert_eq!(n("سی سی ادرار"), "سی سی ادرار");
        // Two numbers side by side are never merged.
        assert_eq!(n("سرم 1200 30 در 24 ساعت"), "سرم 1200 30 در 24 ساعت");
        // A trailing «و» stays in the sentence.
        assert_eq!(n("58 و بیمار"), "58 و بیمار");
        assert_eq!(n("پنجاه و"), "پنجاه و");
        // Disabled with DigitStyle::Keep.
        assert_eq!(
            join_spoken_integers("50 و هشت", DigitStyle::Keep),
            "50 و هشت"
        );
    }

    #[test]
    fn punctuation_persian_digits_and_existing_decimals() {
        assert_eq!(n("سن 50 و هشت، جنس مرد"), "سن 58، جنس مرد");
        assert_eq!(n("دما 37 و نیم."), "دما 37.5.");
        assert_eq!(n("دما 38 ممیز پنج دهم و نبض 90 و 2"), "دما 38.5 و نبض 92");
        assert_eq!(
            join_spoken_integers("۵۰ و هشت ساله", DigitStyle::Persian),
            "۵۸ ساله"
        );
        assert_eq!(n("کراتینین 1 و بیست و پنج صدم"), "کراتینین 1.25");
        assert_eq!(n("50 و هشت دهم"), "50.8");
    }

    #[test]
    fn several_numbers_and_lines() {
        assert_eq!(
            j("Hb 11 ممیز دو دهم و Cr 1 ممیز چهار دهم\nT 38 ممیز پنج"),
            "Hb 11.2 و Cr 1.4\nT 38.5"
        );
    }
}
