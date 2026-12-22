//! Final fidelity guard (Step 1).
//!
//! Every rewriting stage of the pipeline must leave three things exactly as
//! the clinician dictated them:
//!
//! * **numbers** — every digit sequence in order, including its decimal /
//!   ratio separators (`38.5`, `120/80`), and the dose **unit** that follows
//!   it, compared by canonical unit id ([`super::units`]): `5 mg` →
//!   `5 mg` is fine, `5 میلی‌گرم` → `5 mg` is fine, `5 mg` → `5 mcg` or
//!   `5` is not;
//! * **identifiers with digits** (`SpO2`, `HbA1c`, `q8h`, `T4`, `CO2`) —
//!   every one in the input must survive (case-insensitively); a new one may
//!   appear only when an applied rule target writes it (`اشباع اکسیژن` →
//!   `SpO2`). Concentration codes (`D5W`, `D10W`, `D5S`) are numbers with a
//!   `%` unit, so `دکستروز 5 درصد در آب` → `D5W` keeps its `5 %`;
//! * **negations** — the number of negation cues
//!   ([`super::negation::count_negation_cues`]: Persian `نه`, `نمی‌…`,
//!   `ن`-verbs such as `ندارد`/`نیست`/`نشد`, `عدم`, `منفی`, `بدون`, …;
//!   English `no`, `not`, `denies`, `negative`, `without`, `absent`, `non-…`).
//!
//! [`Signature`] captures all three; [`check`] compares two signatures. The
//! pipeline ([`super::Pipeline::process`]) runs the guard after its last
//! stage: on any difference it re-runs the offending sentence stage by stage,
//! skipping each stage whose output breaks fidelity, and falls back to the
//! pre-correction (normalized) text of that sentence if needed. The
//! terminology engine also refuses, at load time, any rule whose target does
//! not preserve its own source's signature.

use std::collections::BTreeSet;

use crate::processing::negation::count_negation_cues;
use crate::processing::units::match_unit_at;

/// A number as dictated (ASCII digits, separators kept) and the canonical id
/// of the unit written right after it, if any.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct NumberItem {
    /// Digits with internal `.`/`,`/`/`/`:` separators, ASCII.
    pub value: String,
    /// Canonical unit id ([`super::units::Unit::canonical`]).
    pub unit: Option<&'static str>,
}

/// What the guard compares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signature {
    /// Numbers with their units, in text order.
    pub numbers: Vec<NumberItem>,
    /// Latin identifiers carrying digits (`spo2`, `q8h`), lowercased, sorted.
    pub identifiers: Vec<String>,
    /// Negation cue count.
    pub negations: usize,
}

/// Which part of the signature changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Violation {
    /// A digit sequence, separator or dose unit was lost, added or changed.
    Numbers,
    /// A digit-bearing identifier was lost or an unknown one was added.
    Identifiers,
    /// The number of negation cues changed.
    Negations,
}

impl Violation {
    /// Stable short name (safe to log: carries no transcript text).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Numbers => "numbers",
            Self::Identifiers => "identifiers",
            Self::Negations => "negations",
        }
    }
}

fn digit_value(ch: char) -> Option<char> {
    match ch {
        '0'..='9' => Some(ch),
        '\u{06F0}'..='\u{06F9}' => char::from_digit(ch as u32 - 0x06F0, 10),
        '\u{0660}'..='\u{0669}' => char::from_digit(ch as u32 - 0x0660, 10),
        _ => None,
    }
}

fn number_separator(ch: char) -> Option<char> {
    match ch {
        '.' | '\u{066B}' => Some('.'),
        ',' | '\u{066C}' => Some(','),
        '/' => Some('/'),
        ':' => Some(':'),
        _ => None,
    }
}

/// Dextrose concentration codes starting at char `i` (the `D`): `D5`,
/// `D10W`, `D5S`, `D5NS`, `D5LR`, `D5.0W`. Returns the number item and the
/// end index. A water/saline/LR suffix implies `%` (`D5W` = 5% dextrose in
/// water); a bare `D5` carries no unit.
fn concentration_code(chars: &[(usize, char)], i: usize) -> Option<(NumberItem, usize)> {
    if !matches!(chars.get(i)?.1, 'D' | 'd') {
        return None;
    }
    if i > 0 && chars[i - 1].1.is_alphanumeric() {
        return None;
    }
    let mut j = i + 1;
    let mut value = String::new();
    loop {
        while let Some(d) = chars.get(j).and_then(|&(_, c)| digit_value(c)) {
            value.push(d);
            j += 1;
        }
        if !value.is_empty()
            && let Some(sep) = chars.get(j).and_then(|&(_, c)| number_separator(c))
            && sep != '/'
            && chars
                .get(j + 1)
                .is_some_and(|&(_, c)| digit_value(c).is_some())
        {
            value.push(sep);
            j += 1;
            continue;
        }
        break;
    }
    if value.is_empty() {
        return None;
    }
    let mut k = j;
    while chars
        .get(k)
        .is_some_and(|&(_, c)| c.is_ascii_alphanumeric())
    {
        k += 1;
    }
    let suffix: String = chars[j..k]
        .iter()
        .map(|&(_, c)| c.to_ascii_lowercase())
        .collect();
    let unit = match suffix.as_str() {
        "" => None,
        "w" | "s" | "ns" | "lr" => Some("%"),
        _ => return None,
    };
    Some((NumberItem { value, unit }, k))
}

/// Computes the fidelity signature of `text`.
pub fn signature(text: &str) -> Signature {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut numbers = Vec::new();
    let mut identifiers = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i].1;
        if digit_value(ch).is_none() {
            i += 1;
            continue;
        }
        let prev_latin = i > 0 && chars[i - 1].1.is_ascii_alphabetic();
        if prev_latin {
            // Identifier: the whole [A-Za-z0-9] run around this digit.
            let mut s = i;
            while s > 0 && chars[s - 1].1.is_ascii_alphanumeric() {
                s -= 1;
            }
            let mut e = i;
            while e < chars.len()
                && (chars[e].1.is_ascii_alphanumeric() || digit_value(chars[e].1).is_some())
            {
                e += 1;
            }
            if let Some((item, end)) = concentration_code(&chars, s) {
                numbers.push(item);
                i = end;
                continue;
            }
            let token: String = chars[s..e]
                .iter()
                .map(|&(_, c)| digit_value(c).unwrap_or(c).to_ascii_lowercase())
                .collect();
            identifiers.push(token);
            i = e;
            continue;
        }
        // Number: digits with internal separators.
        let mut value = String::new();
        let mut j = i;
        loop {
            while j < chars.len()
                && let Some(d) = digit_value(chars[j].1)
            {
                value.push(d);
                j += 1;
            }
            if j + 1 < chars.len()
                && let Some(sep) = number_separator(chars[j].1)
                && digit_value(chars[j + 1].1).is_some()
            {
                value.push(sep);
                j += 1;
                continue;
            }
            // A spoken ratio «140 روی 85» is the same value as `140/85`
            // (blood pressure written in the form notation, context stage).
            if let Some(next) = ratio_word_end(&chars, j) {
                value.push('/');
                j = next;
                continue;
            }
            break;
        }
        // Unit: right after the number, or after spaces / one ZWNJ.
        let mut k = j;
        while k < chars.len() && matches!(chars[k].1, ' ' | '\t' | '\u{200c}') {
            k += 1;
        }
        let unit = (k < chars.len())
            .then(|| match_unit_at(text, chars[k].0).map(|(c, _)| c))
            .flatten();
        numbers.push(NumberItem { value, unit });
        i = j;
    }
    identifiers.sort();
    Signature {
        numbers,
        identifiers,
        negations: count_negation_cues(text),
    }
}

/// When `chars[j..]` is « روی » followed by a digit, the index of that digit.
fn ratio_word_end(chars: &[(usize, char)], j: usize) -> Option<usize> {
    const RATIO: [char; 5] = [' ', 'ر', 'و', 'ی', ' '];
    let end = j + RATIO.len();
    (end < chars.len()
        && chars[j..end].iter().map(|&(_, c)| c).eq(RATIO)
        && digit_value(chars[end].1).is_some())
    .then_some(end)
}

/// Compares `before` (what was dictated) with `after` (what a stage wrote).
/// `allowed_new` lists identifiers a rule may introduce (lowercased).
pub fn check(
    before: &Signature,
    after: &Signature,
    allowed_new: &BTreeSet<String>,
) -> Result<(), Violation> {
    if before.numbers != after.numbers {
        return Err(Violation::Numbers);
    }
    if before.negations != after.negations {
        return Err(Violation::Negations);
    }
    // Multiset: every input identifier survives; extras must be allowed.
    let mut remaining: Vec<&String> = after.identifiers.iter().collect();
    for id in &before.identifiers {
        match remaining.iter().position(|r| *r == id) {
            Some(pos) => {
                remaining.remove(pos);
            }
            None => return Err(Violation::Identifiers),
        }
    }
    if remaining.iter().any(|r| !allowed_new.contains(*r)) {
        return Err(Violation::Identifiers);
    }
    Ok(())
}

/// Convenience: [`check`] on two texts.
pub fn check_texts(
    before: &str,
    after: &str,
    allowed_new: &BTreeSet<String>,
) -> Result<(), Violation> {
    check(&signature(before), &signature(after), allowed_new)
}

/// True when a rule target preserves its source's numbers and negations and
/// keeps every digit identifier of the source (used when loading rules).
pub fn rule_preserves_fidelity(source: &str, target: &str) -> bool {
    let s = signature(source);
    let t = signature(target);
    let allowed: BTreeSet<String> = t.identifiers.iter().cloned().collect();
    check(&s, &t, &allowed).is_ok()
}

/// Splits `text` into sentences: each piece is `(body, trailing_separator)`.
/// A sentence ends after `.`, `!`, `?`, `؟`, `…` followed by whitespace, or
/// at a newline. A `.` between digits (`38.5`) never ends a sentence.
pub fn split_sentences(text: &str) -> Vec<(&str, &str)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        let (b, ch) = chars[i];
        let terminal = matches!(ch, '.' | '!' | '?' | '؟' | '…')
            && chars.get(i + 1).is_none_or(|&(_, n)| n.is_whitespace());
        if terminal || ch == '\n' {
            let body_end = if ch == '\n' { b } else { b + ch.len_utf8() };
            let mut j = if ch == '\n' { i } else { i + 1 };
            while j < chars.len() && chars[j].1.is_whitespace() {
                j += 1;
            }
            let sep_end = chars.get(j).map(|&(b, _)| b).unwrap_or(text.len());
            out.push((&text[start..body_end], &text[body_end..sep_end]));
            start = sep_end;
            i = j;
            continue;
        }
        i += 1;
    }
    if start < text.len() {
        out.push((&text[start..], ""));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    #[test]
    fn units_are_compared_canonically() {
        assert!(check_texts("5 میلی\u{200c}گرم", "5 mg", &none()).is_ok());
        assert!(check_texts("500 ml", "500 mL", &none()).is_ok());
        assert!(check_texts("98 %", "98%", &none()).is_ok());
        assert_eq!(
            check_texts("5 mg", "5 mcg", &none()),
            Err(Violation::Numbers)
        );
        assert_eq!(check_texts("5 mg", "5", &none()), Err(Violation::Numbers));
        assert_eq!(
            check_texts("38.5", "38 5", &none()),
            Err(Violation::Numbers)
        );
    }

    #[test]
    fn identifiers_and_concentration_codes() {
        let allowed: BTreeSet<String> = ["spo2".to_string()].into();
        assert!(check_texts("اشباع اکسیژن 94 درصد", "SpO2 94%", &allowed).is_ok());
        assert_eq!(
            check_texts("اشباع اکسیژن", "SpO3", &allowed),
            Err(Violation::Identifiers)
        );
        assert_eq!(
            check_texts("q8h", "q6h", &allowed),
            Err(Violation::Identifiers)
        );
        assert!(check_texts("دکستروز 5 درصد در آب", "D5W", &none()).is_ok());
        assert!(check_texts("دکستروز 5", "D5", &none()).is_ok());
        assert!(check_texts("دکستروز 5.0 درصد", "D5.0W", &none()).is_ok());
        assert_eq!(
            check_texts("دکستروز 5", "D5W", &none()),
            Err(Violation::Numbers)
        );
        assert_eq!(
            check_texts("دکستروز 5 درصد در آب", "D10W", &none()),
            Err(Violation::Numbers)
        );
    }

    #[test]
    fn negations_are_counted() {
        assert_eq!(
            check_texts("تب ندارد", "تب دارد", &none()),
            Err(Violation::Negations)
        );
        assert_eq!(
            check_texts("no chest pain", "chest pain", &none()),
            Err(Violation::Negations)
        );
        assert!(check_texts("HBsAg منفی", "HBsAg negative", &none()).is_ok());
    }

    #[test]
    fn sentences_split_on_terminals_not_decimals() {
        let parts = split_sentences("دما 38.5 است. تب ندارد\nخوب");
        let bodies: Vec<&str> = parts.iter().map(|p| p.0).collect();
        assert_eq!(bodies, ["دما 38.5 است.", "تب ندارد", "خوب"]);
        let rejoined: String = parts.iter().map(|(a, b)| format!("{a}{b}")).collect();
        assert_eq!(rejoined, "دما 38.5 است. تب ندارد\nخوب");
    }
}
