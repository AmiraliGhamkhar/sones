//! Shared unit lexicon (Step 1): the single list of clinical units the text
//! pipeline knows, used by numeric-span protection ([`super::numbers`]),
//! the scientific formatter ([`super::formatter`]) and the final fidelity
//! guard ([`super::fidelity`]).
//!
//! Every unit has one canonical id (`mg`, `mL`, `%`, `°C`, …) and the
//! written forms that mean it: Latin spellings (`ml`, `cc`), Persian spoken
//! forms (`میلی‌گرم`, `درصد`) whose word separator may be a space, a ZWNJ or
//! nothing. The guard compares *canonical ids*, so re-casing `ml` → `mL` or
//! the formatter's spacing is not a change, while losing `mg` or turning
//! `mg` into `mcg` is.
//!
//! The protection and formatter tables below are the exact lists those
//! stages used before Step 1 (their order is behavior: longest-first
//! alternations), now kept here next to the lexicon. A unit test proves every
//! entry of those tables resolves to a lexicon unit, so the lists cannot
//! drift apart.

/// One clinical unit: canonical id plus every written form.
#[derive(Debug, Clone, Copy)]
pub struct Unit {
    /// Canonical id (the style-guide spelling where one exists).
    pub canonical: &'static str,
    /// Latin written forms, matched case-insensitively (multi-letter).
    pub latin: &'static [&'static str],
    /// Case-sensitive Latin forms (single letters: `g`, `L`, `C`, `U`).
    pub latin_exact: &'static [&'static str],
    /// Persian spoken forms as word sequences; between words any of
    /// space / ZWNJ / nothing is accepted.
    pub persian: &'static [&'static [&'static str]],
}

/// The unit lexicon. Compound units come first only for readability;
/// matching is always longest-form-first ([`match_unit_at`]).
pub const UNITS: &[Unit] = &[
    // --- compound concentration / rate units ---------------------------
    u("mg/kg/day", &["mg/kg/day", "mg/kg/d"], &[], &[]),
    u("mcg/kg/min", &["mcg/kg/min"], &[], &[]),
    u("mg/kg", &["mg/kg"], &[], &[]),
    u("mcg/kg", &["mcg/kg"], &[], &[]),
    u("mL/kg", &["ml/kg"], &[], &[]),
    u("mg/dL", &["mg/dl", "mg%"], &[], &[]),
    u("g/dL", &["g/dl"], &[], &[]),
    u("mmol/L", &["mmol/l"], &[], &[]),
    u("mEq/L", &["meq/l"], &[], &[]),
    u("ng/mL", &["ng/ml"], &[], &[]),
    u("pg/mL", &["pg/ml"], &[], &[]),
    u("mL/min", &["ml/min"], &[], &[]),
    u("mL/h", &["ml/h", "ml/hr"], &[], &[]),
    u("cmH2O", &["cmh2o"], &[], &[&["سانتی", "متر", "آب"]]),
    u("mmHg", &["mmhg", "mm hg"], &[], &[&["میلی", "متر", "جیوه"]]),
    // --- mass ------------------------------------------------------------
    u("mcg", &["mcg", "µg", "μg", "ug"], &[], &[&["میکرو", "گرم"]]),
    u("mg", &["mg", "mgs"], &[], &[&["میلی", "گرم"]]),
    u("kg", &["kg"], &[], &[&["کیلو", "گرم"]]),
    u("g", &["gr"], &["g"], &[&["گرم"]]),
    // --- volume ----------------------------------------------------------
    // `cc` is the same quantity as mL (the style guide writes mL; the
    // formatter never swaps it, but the guard treats them as one unit).
    u(
        "mL",
        &["ml", "cc"],
        &[],
        &[&["میلی", "لیتر"], &["سی", "سی"]],
    ),
    u("dL", &["dl"], &[], &[&["دسی", "لیتر"]]),
    u("L", &[], &["L", "l"], &[&["لیتر"]]),
    // --- amount ----------------------------------------------------------
    u("mEq", &["meq"], &[], &[&["میلی", "اکی", "والان"]]),
    u("mmol", &["mmol"], &[], &[&["میلی", "مول"]]),
    u("IU", &["iu"], &[], &[&["واحد", "بین", "المللی"]]),
    u("units", &["units", "unit"], &["U"], &[&["واحد"]]),
    // --- length ----------------------------------------------------------
    u("mm", &["mm"], &[], &[&["میلی", "متر"]]),
    u("cm", &["cm"], &[], &[&["سانتی", "متر"]]),
    u("km", &["km"], &[], &[&["کیلو", "متر"]]),
    // --- rate / ratio ----------------------------------------------------
    u("bpm", &["bpm"], &[], &[]),
    u(
        "/min",
        &["/min"],
        &[],
        &[&["بار", "در", "دقیقه"], &["در", "دقیقه"]],
    ),
    u("%", &["%", "percent"], &[], &[&["درصد"]]),
    // --- temperature -----------------------------------------------------
    u(
        "°C",
        &["°c"],
        &["C"],
        &[&["درجه", "سانتی", "گراد"], &["درجه", "سانتیگراد"]],
    ),
    u("°F", &["°f"], &["F"], &[&["درجه", "فارنهایت"]]),
    u("°", &["°"], &[], &[&["درجه"]]),
    // --- time (durations and frequencies) --------------------------------
    u("min", &["min", "mins"], &[], &[&["دقیقه"]]),
    u("h", &["hr", "hrs", "hour", "hours"], &["h"], &[&["ساعت"]]),
    u("d", &["day", "days"], &[], &[&["روز"]]),
    u("wk", &["week", "weeks"], &[], &[&["هفته"]]),
    u("mo", &["month", "months"], &[], &[&["ماه"]]),
];

const fn u(
    canonical: &'static str,
    latin: &'static [&'static str],
    latin_exact: &'static [&'static str],
    persian: &'static [&'static [&'static str]],
) -> Unit {
    Unit {
        canonical,
        latin,
        latin_exact,
        persian,
    }
}

// ---------------------------------------------------------------------------
// Stage tables (pre-Step-1 behavior, now centralized).
// ---------------------------------------------------------------------------

/// Latin units of numeric-span protection, in the reference alternation
/// order (case-insensitive, first match wins). Used by
/// [`super::numbers`].
pub const PROTECTION_LATIN: &[&str] = &[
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
    "units",
    "unit",
    "bpm",
    "C",
    "F",
];

/// Persian single-word units of numeric-span protection (reference order).
pub const PROTECTION_PERSIAN: &[&str] = &["درصد", "درجه", "کیلوگرم"];

/// Persian two-part units (`PART1[ ZWNJ]?PART2`) of numeric-span protection.
pub const PROTECTION_PERSIAN_COMPOUND: &[(&str, &str)] = &[
    ("میلی", "گرم"),
    ("میلی", "لیتر"),
    ("میلی", "مول"),
    ("سانتی", "متر"),
];

/// Persian single-word units tried after the compounds (reference order).
pub const PROTECTION_PERSIAN_TAIL: &[&str] = &["گرم", "روز"];

/// Persian time units of the duration/frequency protection pattern.
pub const PROTECTION_TIME_FA: &[&str] = &["دقیقه", "ساعت", "هفته", "ماه"];

/// Formatter: units and symbols re-cased anywhere (lowercase key →
/// canonical written form).
pub const FORMAT_ANYWHERE: &[(&str, &str)] = &[
    ("mg/dl", "mg/dL"),
    ("g/dl", "g/dL"),
    ("mmol/l", "mmol/L"),
    ("meq/l", "mEq/L"),
    ("ng/ml", "ng/mL"),
    ("pg/ml", "pg/mL"),
    ("ml/min", "mL/min"),
    ("ml/h", "mL/h"),
    ("ml/hr", "mL/hr"),
    ("ml/kg", "mL/kg"),
    ("mmhg", "mmHg"),
    ("cmh2o", "cmH2O"),
    ("spo2", "SpO2"),
    ("hba1c", "HbA1c"),
];

/// Formatter: units re-cased / spaced only right after a number.
pub const FORMAT_AFTER_NUMBER: &[(&str, &str)] = &[
    ("mg", "mg"),
    ("mcg", "mcg"),
    ("kg", "kg"),
    ("ml", "mL"),
    ("dl", "dL"),
    ("bpm", "bpm"),
    ("cm", "cm"),
    ("mm", "mm"),
    ("meq", "mEq"),
    ("units", "units"),
    ("mg/kg", "mg/kg"),
    ("mcg/kg/min", "mcg/kg/min"),
    ("°c", "°C"),
];

/// Formatter: case-sensitive single-letter units spaced after a number.
pub const FORMAT_SINGLE_LETTER: &[&str] = &["g", "L"];

/// Formatter: never re-cased (`Mg` is magnesium, not milligrams).
pub const FORMAT_NEVER: &[&str] = &["Mg"];

// ---------------------------------------------------------------------------
// Matching.
// ---------------------------------------------------------------------------

const ZWNJ: char = '\u{200c}';

fn is_letter(c: char) -> bool {
    c.is_alphabetic() || c == ZWNJ || c == '\u{200d}'
}

/// Canonical id of a Latin unit spelling (whole string), if any.
pub fn canonical_latin(written: &str) -> Option<&'static str> {
    let lower = written.to_lowercase();
    UNITS.iter().find_map(|unit| {
        (unit.latin_exact.contains(&written) || unit.latin.iter().any(|l| *l == lower))
            .then_some(unit.canonical)
    })
}

/// Matches the longest unit form starting at byte `i` of `text`. Returns
/// `(canonical, end_byte)`. A Latin form must not be followed by a Latin
/// letter, a Persian form not by a letter (so `گرم` does not match inside
/// `گرما`); a ZWNJ after a Persian form counts as a separator.
pub fn match_unit_at(text: &str, i: usize) -> Option<(&'static str, usize)> {
    let rest = &text[i..];
    let mut best: Option<(&'static str, usize)> = None;
    let mut consider = |canonical: &'static str, len: usize| {
        if best.is_none_or(|(_, l)| len > l) {
            best = Some((canonical, len));
        }
    };
    for unit in UNITS {
        for form in unit.latin {
            if let Some(len) = prefix_ci(rest, form)
                && latin_boundary(&rest[len..], form)
            {
                consider(unit.canonical, len);
            }
        }
        for form in unit.latin_exact {
            if rest.starts_with(form) && latin_boundary(&rest[form.len()..], form) {
                consider(unit.canonical, form.len());
            }
        }
        for words in unit.persian {
            // A ZWNJ after the unit is a separator (the matcher treats
            // ZWNJ ≡ space), not a word continuation.
            if let Some(len) = persian_form(rest, words)
                && !rest[len..]
                    .chars()
                    .next()
                    .is_some_and(|c| c != ZWNJ && is_letter(c))
            {
                consider(unit.canonical, len);
            }
        }
    }
    best.map(|(c, len)| (c, i + len))
}

/// Case-insensitive ASCII-ish prefix match; returns the byte length of the
/// matched prefix of `text`.
fn prefix_ci(text: &str, form: &str) -> Option<usize> {
    let mut t = text.char_indices();
    for want in form.chars() {
        let (_, have) = t.next()?;
        if have != want && !have.to_lowercase().eq(want.to_lowercase()) {
            return None;
        }
    }
    Some(t.next().map(|(b, _)| b).unwrap_or(text.len()))
}

fn latin_boundary(after: &str, form: &str) -> bool {
    // `%` and symbol-ended forms need no boundary.
    if !form
        .chars()
        .last()
        .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        return true;
    }
    !after
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
}

/// Matches a Persian word sequence with a flexible separator (space, ZWNJ
/// or nothing) between words; returns the byte length.
fn persian_form(text: &str, words: &[&str]) -> Option<usize> {
    let mut pos = 0;
    for (k, word) in words.iter().enumerate() {
        if k > 0 {
            let rest = &text[pos..];
            if rest.starts_with(' ') {
                pos += 1;
            } else if rest.starts_with(ZWNJ) {
                pos += ZWNJ.len_utf8();
            }
        }
        if !text[pos..].starts_with(word) {
            return None;
        }
        pos += word.len();
    }
    Some(pos)
}

/// Every Latin written form known to the lexicon (for the coverage test and
/// lint tooling).
pub fn all_latin_forms() -> impl Iterator<Item = &'static str> {
    UNITS
        .iter()
        .flat_map(|u| u.latin.iter().chain(u.latin_exact.iter()).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixed clinical symbols in the formatter tables that are not units.
    const FORMAT_SYMBOLS: &[&str] = &["SpO2", "HbA1c"];

    #[test]
    fn stage_tables_resolve_to_lexicon_units() {
        for form in PROTECTION_LATIN {
            assert!(canonical_latin(form).is_some(), "protection unit {form}");
        }
        for (key, canonical) in FORMAT_ANYWHERE.iter().chain(FORMAT_AFTER_NUMBER) {
            if FORMAT_SYMBOLS.contains(canonical) {
                continue;
            }
            assert!(canonical_latin(key).is_some(), "formatter unit {key}");
            assert_eq!(
                canonical_latin(key),
                canonical_latin(canonical),
                "formatter maps {key} -> {canonical} across units"
            );
        }
        for form in FORMAT_SINGLE_LETTER {
            assert!(canonical_latin(form).is_some(), "{form}");
        }
        for word in PROTECTION_PERSIAN
            .iter()
            .chain(PROTECTION_PERSIAN_TAIL)
            .chain(PROTECTION_TIME_FA)
        {
            assert!(match_unit_at(word, 0).is_some(), "persian unit {word}");
        }
        for (a, b) in PROTECTION_PERSIAN_COMPOUND {
            for sep in ["", " ", "\u{200c}"] {
                let w = format!("{a}{sep}{b}");
                assert!(match_unit_at(&w, 0).is_some(), "persian unit {w}");
            }
        }
    }

    #[test]
    fn longest_form_and_boundaries() {
        assert_eq!(match_unit_at("mg/dL x", 0), Some(("mg/dL", 5)));
        assert_eq!(match_unit_at("mg x", 0), Some(("mg", 2)));
        assert_eq!(match_unit_at("mgx", 0), None);
        assert_eq!(match_unit_at("Mg", 0).map(|m| m.0), Some("mg"));
        let w = "میلی\u{200c}متر جیوه";
        assert_eq!(match_unit_at(w, 0).map(|m| m.0), Some("mmHg"));
        assert_eq!(match_unit_at("میلیگرم", 0).map(|m| m.0), Some("mg"));
        assert_eq!(match_unit_at("گرما", 0), None);
        assert_eq!(match_unit_at("98%", 2).map(|m| m.0), Some("%"));
        assert_eq!(canonical_latin("cc"), Some("mL"));
        assert_eq!(canonical_latin("ML"), Some("mL"));
    }
}
