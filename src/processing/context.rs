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
//! * **Vital signs in the form notation** (owner, 2026-12-22): after a
//!   vital-sign label the terminology stage wrote, the spoken connectors
//!   become the written notation of the nursing forms — «تی ۳۶.۷» →
//!   `T 36.7` (only for 30–45, a body temperature), `SpO2 97 درصد` → `SpO2 97%`, `PR 88 در دقیقه` → `PR 88/min`
//!   (also `RR`, `HR`, «بار در دقیقه»), `BP 140 روی 85` → `BP 140/85`, and
//!   «میلی‌متر جیوه» after a number → `mmHg` (a «روی» ratio followed by
//!   it becomes `140/85 mmHg` without a label). Only digits count as the
//!   number here; a bare «درجه» stays as dictated (it may be an angle or a
//!   grade, and the guard treats it as a different unit from `°C`).
//!
//! * **Catheter gauge** (owner, 2026-12-24): «سایز ۲۰ جی» (also heard
//!   «چی») → `20G`, only for a whole number 14–26 right after «سایز».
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
    let out = vital_labels(out);
    mmhg(out).join(" ")
}

/// The letter G as dictated after a catheter size («جی», heard «چی»).
const GAUGE_LETTERS: &[&str] = &["جی", "چی", "g"];

/// Vital-sign labels the terminology stage writes, lowercased.
const PER_MINUTE_LABELS: &[&str] = &["pr", "rr", "hr"];

/// A digit number (`88`, `36.7`) with no punctuation after it.
fn is_bare_digits(word: &str) -> bool {
    !word.is_empty()
        && word.chars().all(|c| c.is_ascii_digit() || c == '.')
        && word.starts_with(|c: char| c.is_ascii_digit())
        && word.ends_with(|c: char| c.is_ascii_digit())
}

/// A digit number, possibly followed by clause punctuation.
fn is_digits(word: &str) -> bool {
    is_bare_digits(core(word).as_str()) && word.starts_with(|c: char| c.is_ascii_digit())
}

/// A body temperature in °C (30–45): «تی ۴» is not a temperature (it may be
/// the thyroid hormone said with a digit), so it stays as dictated.
fn is_body_temperature(word: &str) -> bool {
    core(word)
        .parse::<f64>()
        .is_ok_and(|t| (30.0..=45.0).contains(&t))
}

/// The vital-sign notation after a label (module docs).
fn vital_labels(words: Vec<String>) -> Vec<String> {
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut out: Vec<String> = Vec::with_capacity(w.len());
    let mut i = 0;
    while i < w.len() {
        let label = core(w[i]);
        out.push(w[i].to_string());
        // «تی» right before a number is the temperature label T.
        if label == "تی" && i + 1 < w.len() && is_digits(w[i + 1]) && is_body_temperature(w[i + 1])
        {
            *out.last_mut().unwrap() = with_trailing("T", w[i]);
        }
        let n = i + 1;
        if label == "spo2" && n + 1 < w.len() && is_bare_digits(w[n]) && core(w[n + 1]) == "درصد"
        {
            out.push(with_trailing(&format!("{}%", w[n]), w[n + 1]));
            i = n + 2;
            continue;
        }
        if PER_MINUTE_LABELS.contains(&label.as_str()) && n < w.len() && is_bare_digits(w[n]) {
            let mut k = n + 1;
            if k < w.len() && core(w[k]) == "بار" && !ends_clause(w[k]) {
                k += 1;
            }
            if k + 1 < w.len() && w[k] == "در" && core(w[k + 1]) == "دقیقه" {
                out.push(with_trailing(&format!("{}/min", w[n]), w[k + 1]));
                i = k + 2;
                continue;
            }
        }
        // «سایز ۲۰ جی» → `20G` (IV catheter gauge, owner 2026-12-24): only
        // a whole number 14–26 after «سایز» and before the letter name.
        if label == "سایز"
            && n + 1 < w.len()
            && is_bare_digits(w[n])
            && w[n].parse::<u32>().is_ok_and(|g| (14..=26).contains(&g))
            && GAUGE_LETTERS.contains(&core(w[n + 1]).as_str())
        {
            out.push(with_trailing(&format!("{}G", w[n]), w[n + 1]));
            i = n + 2;
            continue;
        }
        if label == "bp"
            && n + 2 < w.len()
            && is_bare_digits(w[n])
            && w[n + 1] == "روی"
            && is_digits(w[n + 2])
        {
            out.push(with_trailing(
                &format!("{}/{}", w[n], core(w[n + 2])),
                w[n + 2],
            ));
            i = n + 3;
            continue;
        }
        i += 1;
    }
    out
}

/// Words of «میلی‌متر جیوه» starting at `i`: their count, if present.
fn mmhg_at(w: &[&str], i: usize) -> Option<usize> {
    let forms: [&[&str]; 2] = [&["میلیمتر", "جیوه"], &["میلی", "متر", "جیوه"]];
    forms.iter().find_map(|form| {
        let n = form.len();
        if i + n > w.len() || w[i..i + n - 1].iter().any(|x| ends_clause(x)) {
            return None;
        }
        w[i..i + n]
            .iter()
            .map(|x| core(x))
            .eq(form.iter().map(|f| f.to_string()))
            .then_some(n)
    })
}

/// «میلی‌متر جیوه» after a number → `mmHg`; a bare «a روی b» ratio right
/// before it → `a/b mmHg`.
fn mmhg(words: Vec<String>) -> Vec<String> {
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut out: Vec<String> = Vec::with_capacity(w.len());
    let mut i = 0;
    while i < w.len() {
        if i + 2 < w.len()
            && is_bare_digits(w[i])
            && w[i + 1] == "روی"
            && is_bare_digits(w[i + 2])
            && let Some(n) = mmhg_at(&w, i + 3)
        {
            out.push(format!("{}/{}", w[i], w[i + 2]));
            out.push(with_trailing("mmHg", w[i + 2 + n]));
            i += 3 + n;
            continue;
        }
        if i > 0
            && is_number_unit_host(w[i - 1])
            && let Some(n) = mmhg_at(&w, i)
        {
            out.push(with_trailing("mmHg", w[i + n - 1]));
            i += n;
            continue;
        }
        out.push(w[i].to_string());
        i += 1;
    }
    out
}

/// A number (`85`) or a ratio (`140/85`) with nothing attached after it.
fn is_number_unit_host(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '/')
        && word.ends_with(|c: char| c.is_ascii_digit())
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

    #[test]
    fn vital_signs_take_the_form_notation_after_their_label() {
        assert_eq!(
            apply("PR 88 در دقیقه، تی 36.7 درجه، SpO2 97 درصد، BP 140 روی 85 میلی متر جیوه"),
            "PR 88/min، T 36.7 درجه، SpO2 97%، BP 140/85 mmHg"
        );
        assert_eq!(
            apply("PR، 92، تی، 37.8 درجه، SpO2، 94 درصد، BP، 130 روی 85"),
            "PR، 92، T، 37.8 درجه، SpO2، 94%، BP، 130/85"
        );
        assert_eq!(apply("RR 22 بار در دقیقه است"), "RR 22/min است");
        assert_eq!(apply("HR 110 بار در دقیقه"), "HR 110/min");
        assert_eq!(
            apply("فشار خون 140 روی 90 میلی\u{200c}متر جیوه است"),
            "فشار خون 140/90 mmHg است"
        );
    }

    #[test]
    fn vital_sign_rewrites_need_their_label_and_digits() {
        // no label: the words stay as dictated
        assert_eq!(apply("94 درصد بیماران"), "94 درصد بیماران");
        assert_eq!(apply("هر 15 دقیقه"), "هر 15 دقیقه");
        assert_eq!(apply("2 روی 3"), "2 روی 3");
        // «تی» before a number that is not a body temperature stays
        assert_eq!(apply("تی 4 پایین است"), "تی 4 پایین است");
        assert_eq!(apply("پی تی 12 ثانیه"), "پی تی 12 ثانیه");
        // number words are not digits
        assert_eq!(apply("SpO2 نود درصد"), "SpO2 نود درصد");
        assert_eq!(apply("BP 140 روی نود"), "BP 140 روی نود");
        // a bare «درجه» is never °C
        assert_eq!(apply("تی 38 درجه"), "T 38 درجه");
    }
}
