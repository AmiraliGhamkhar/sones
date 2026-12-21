//! Context-gated clinical rewrites (v0.3.1).
//!
//! Two owner decisions (2026-12-21) need a neighbour, not just a phrase, so
//! they cannot be plain terminology rules (`data/corrections.toml` maps a
//! phrase wherever it occurs):
//!
//! * **Route «زیر پوستی» / «زیرجلدی» → `SC`** only next to a drug, a dose
//!   or an injection: a dose unit after a number («۱۰ واحد», «20 mg»), an
//!   injection word («تزریق», «آمپول», «سرنگ», «دوز»), or a drug usually
//!   given subcutaneously («انسولین», «هپارین», `insulin`, `heparin` …)
//!   within [`WINDOW`] words in the same clause. A finding noun right before
//!   the route word keeps it Persian («آمفیزم زیر پوستی», «خونریزی زیر
//!   پوستی ندارد»): there it is an anatomical layer, not a route.
//! * **«سی سی» → `mL`** only as a unit right after a number («۵ سی سی» →
//!   `5 mL`, «پنج سی سی» → «پنج mL»). The number itself is never touched;
//!   anywhere else «سی سی» is left as dictated (it is also the letters C C
//!   and thirty-thirty).
//!
//! The stage runs after terminology and before the formatter, on committed
//! sentences only. It never changes a digit, a unit (the fidelity guard
//! treats «سی سی» and `mL` as the same unit) or a negation, and it is
//! deterministic.

use crate::processing::lexicon::{LETTER_NAMES, NUMBER_WORDS};
use crate::processing::units::match_unit_at;

/// Words on either side of the route phrase searched for a cue.
pub const WINDOW: usize = 3;

/// Bare route spellings (ZWNJ and space removed) written `SC` in context.
const SC_ROUTE: &[&[&str]] = &[
    &["زیرپوستی"],
    &["زیرجلدی"],
    &["زیر", "پوستی"],
    &["زیر", "جلدی"],
];

/// Injection and dose words that make a route word a route.
const INJECTION_CUES: &[&str] = &[
    "تزریق",
    "تزریقی",
    "تزریقات",
    "آمپول",
    "ویال",
    "سرنگ",
    "دوز",
    "دارو",
    "داروی",
    "داروهای",
    "injection",
    "injected",
    "inject",
    "dose",
    "ampoule",
    "vial",
    "syringe",
];

/// Drugs commonly given subcutaneously (Persian as dictated, English as the
/// terminology stage writes them).
const SC_DRUG_CUES: &[&str] = &[
    "انسولین",
    "هپارین",
    "انوکساپارین",
    "کلکسان",
    "فراگمین",
    "اریتروپویتین",
    "اپرکس",
    "فوندا",
    "فونداپارینوکس",
    "insulin",
    "heparin",
    "enoxaparin",
    "clexane",
    "dalteparin",
    "fondaparinux",
    "erythropoietin",
    "epoetin",
    "anticoagulant",
];

/// Nouns before which «زیر پوستی» / «زیرجلدی» describes a tissue layer
/// (a finding), never a route.
const FINDING_NOUNS: &[&str] = &[
    "آمفیزم",
    "امفیزم",
    "خونریزی",
    "خونریزیهای",
    "کبودی",
    "اکیموز",
    "هماتوم",
    "ندول",
    "توده",
    "آبسه",
    "کیست",
    "بافت",
    "چربی",
    "ادم",
    "تورم",
    "عفونت",
    "لایه",
    "پورت",
    "زخم",
    "نکروز",
    "سلولیت",
    "emphysema",
    "hematoma",
    "nodule",
    "abscess",
    "edema",
];

/// Dose units (canonical ids of [`crate::processing::units`]) that, after a
/// number, mark a dose.
const DOSE_UNITS: &[&str] = &[
    "mg", "mcg", "g", "mL", "mEq", "mmol", "IU", "units", "mg/kg", "mcg/kg", "mL/kg",
];

/// Clause-ending punctuation attached to a word.
fn ends_clause(word: &str) -> bool {
    word.ends_with(['.', '،', '؛', ':', '!', '?', '؟', ',', ';'])
}

/// The word without edge punctuation, ZWNJ removed, lowercased.
fn core(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\u{200c}')
        .replace('\u{200c}', "")
        .to_lowercase()
}

fn is_number_token(word: &str) -> bool {
    let c = core(word);
    !c.is_empty()
        && (c
            .chars()
            .all(|ch| ch.is_numeric() || matches!(ch, '.' | '/' | '٫'))
            && c.chars().any(char::is_numeric)
            || NUMBER_WORDS.contains(&c.as_str()))
}

/// True when words `[i, j)` hold a dose: a number followed by a dose unit.
fn has_dose(words: &[&str], i: usize, j: usize) -> bool {
    (i..j).any(|k| {
        if k == 0 || !is_number_token(words[k - 1]) {
            return false;
        }
        let rest = words[k..].join(" ");
        match_unit_at(&rest, 0).is_some_and(|(unit, _)| DOSE_UNITS.contains(&unit))
    })
}

fn is_cue(word: &str) -> bool {
    let c = core(word);
    INJECTION_CUES.contains(&c.as_str()) || SC_DRUG_CUES.contains(&c.as_str())
}

/// Length in words of the route phrase starting at `i`, if any.
fn route_at(words: &[&str], i: usize) -> Option<usize> {
    SC_ROUTE.iter().find_map(|form| {
        let n = form.len();
        if i + n > words.len() {
            return None;
        }
        // only the last word may carry punctuation
        if words[i..i + n - 1].iter().any(|w| ends_clause(w)) {
            return None;
        }
        let joined: Vec<String> = words[i..i + n].iter().map(|w| core(w)).collect();
        (joined.iter().map(String::as_str).eq(form.iter().copied())).then_some(n)
    })
}

/// Applies both context rules. Words are separated by single spaces at this
/// stage (normalized text); other whitespace is kept as is.
pub fn apply(text: &str) -> String {
    text.split('\n')
        .map(apply_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn apply_line(line: &str) -> String {
    if line.trim().is_empty() {
        return line.to_string();
    }
    let words: Vec<&str> = line.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        if let Some(n) = route_at(&words, i)
            && sc_context(&words, i, i + n)
        {
            out.push(with_trailing("SC", words[i + n - 1]));
            i += n;
            continue;
        }
        if let Some(n) = cc_at(&words, i) {
            out.push(with_trailing("mL", words[i + n - 1]));
            i += n;
            continue;
        }
        out.push(words[i].to_string());
        i += 1;
    }
    out.join(" ")
}

/// `replacement` followed by the trailing punctuation of `last`.
fn with_trailing(replacement: &str, last: &str) -> String {
    let trimmed = last.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '\u{200c}');
    format!("{replacement}{}", &last[trimmed.len()..])
}

/// Route phrase `[s, e)`: is a drug, dose or injection cue near it?
fn sc_context(words: &[&str], s: usize, e: usize) -> bool {
    if s > 0 && !ends_clause(words[s - 1]) && FINDING_NOUNS.contains(&core(words[s - 1]).as_str()) {
        return false;
    }
    // clause-bounded window
    let mut lo = s;
    while lo > 0 && s - lo < WINDOW && !ends_clause(words[lo - 1]) {
        lo -= 1;
    }
    let mut hi = e;
    if !ends_clause(words[e - 1]) {
        while hi < words.len() && hi - e < WINDOW {
            hi += 1;
            if ends_clause(words[hi - 1]) {
                break;
            }
        }
    }
    words[lo..s].iter().chain(&words[e..hi]).any(|w| is_cue(w))
        || has_dose(words, lo, s)
        || has_dose(words, e, hi)
}

/// «سی سی» (or «سی‌سی», «سیسی») as a unit right after a number: its length in words.
fn cc_at(words: &[&str], i: usize) -> Option<usize> {
    if i == 0 || ends_clause(words[i - 1]) || !is_number_token(words[i - 1]) {
        return None;
    }
    let n = if core(words[i]) == "سیسی" {
        1
    } else if core(words[i]) == "سی"
        && !ends_clause(words[i])
        && words.get(i + 1).is_some_and(|w| core(w) == "سی")
    {
        2
    } else {
        return None;
    };
    // «سی سی یو» (CCU) and longer letter spellings are not the unit
    let last = words[i + n - 1];
    if !ends_clause(last)
        && words
            .get(i + n)
            .is_some_and(|w| LETTER_NAMES.contains(&core(w).as_str()))
    {
        return None;
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_needs_drug_dose_or_injection_context() {
        assert_eq!(apply("انسولین ۱۰ واحد زیر پوستی"), "انسولین ۱۰ واحد SC");
        assert_eq!(apply("heparin 5000 واحد زیرجلدی"), "heparin 5000 واحد SC");
        assert_eq!(apply("زیر پوستی تزریق شد"), "SC تزریق شد");
        assert_eq!(apply("آمفیزم زیر پوستی دارد"), "آمفیزم زیر پوستی دارد");
        assert_eq!(apply("خونریزی زیر پوستی ندارد"), "خونریزی زیر پوستی ندارد");
        assert_eq!(
            apply("آمفیزم زیرجلدی در محل تزریق"),
            "آمفیزم زیرجلدی در محل تزریق"
        );
        assert_eq!(apply("بافت زیر پوستی سالم است"), "بافت زیر پوستی سالم است");
        // a cue in another clause does not count
        assert_eq!(
            apply("انسولین تزریق شد. زیر پوستی کبود است"),
            "انسولین تزریق شد. زیر پوستی کبود است"
        );
        // punctuation is kept
        assert_eq!(apply("هپارین زیرجلدی، هر روز"), "هپارین SC، هر روز");
    }

    #[test]
    fn cc_is_a_unit_only_right_after_a_number() {
        assert_eq!(apply("5 سی سی شربت"), "5 mL شربت");
        assert_eq!(apply("پنج سی سی شربت"), "پنج mL شربت");
        assert_eq!(apply("سی سی سی نرمال سالین"), "سی mL نرمال سالین");
        assert_eq!(apply("2.5 سی‌سی"), "2.5 mL");
        assert_eq!(apply("1000 سیسی و"), "1000 mL و");
        assert_eq!(apply("سرم سی سی"), "سرم سی سی");
        assert_eq!(apply("سی سی یو"), "سی سی یو");
        assert_eq!(apply("5 سی سی یو"), "5 سی سی یو");
    }
}
