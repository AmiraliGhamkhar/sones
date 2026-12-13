//! Scientific-format stage (Phase 5): changes only the *written form* of
//! units and a few fixed clinical symbols, never a value.
//!
//! Runs after terminology and before typography. What it does, per
//! `docs/medical-style-guide.md` §3 and §6:
//!
//! * one space between a number and its unit: `5mg` → `5 mg`,
//!   `120/80mmHg` → `120/80 mmHg`, `37°C` → `37 °C`;
//! * percent written closed: `98 %` → `98%`;
//! * unit case (UCUM): `ml` → `mL`, `mg/dl` → `mg/dL`, `mmol/l` → `mmol/L`,
//!   `mmhg`/`mm Hg` → `mmHg`, `BPM` → `bpm`, `meq/l` → `mEq/L`;
//! * fixed spellings: `spo2`/`SPO2` → `SpO2`, `hba1c` → `HbA1c`.
//!
//! What it never does: add, remove or change a digit, a decimal separator,
//! a range or a ratio; swap one unit for another (`cc`, `µg`, `IU` are left
//! as dictated and only the rule lint keeps them out of rule targets);
//! change any word that is not a unit or one of the fixed symbols. A simple
//! unit (`ml`, `BPM`, `MG`) is only re-cased right after a number; compound
//! units (`mg/dl`) and the fixed symbols are unambiguous anywhere. `Mg`
//! (magnesium) is never touched.
//!
//! Fail-closed guard: if the digit sequence of the output differs from the
//! input in any way, the input is returned unchanged.

/// Units and symbols recognized anywhere (case-insensitive key → canonical).
const ANYWHERE: &[(&str, &str)] = &[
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

/// Units re-cased / spaced only right after a number (case-insensitive key
/// → canonical). Single letters are matched case-sensitively below.
const AFTER_NUMBER: &[(&str, &str)] = &[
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

/// Case-sensitive single-letter units spaced after a number.
const SINGLE_LETTER: &[&str] = &["g", "L"];

/// Never re-cased (magnesium, not milligrams).
const NEVER: &[&str] = &["Mg"];

/// Trailing punctuation kept attached to a token.
const TRAIL: &[char] = &['.', ',', '،', ';', '؛', ':', '!', '?', '؟', ')', ']', '»'];

fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    if NEVER.contains(&key) {
        return None;
    }
    let lower = key.to_lowercase();
    table.iter().find(|(k, _)| *k == lower).map(|(_, v)| *v)
}

/// A unit valid right after a number (canonical form).
fn unit_after_number(key: &str) -> Option<&'static str> {
    if let Some(s) = SINGLE_LETTER.iter().find(|s| **s == key) {
        return Some(s);
    }
    lookup(AFTER_NUMBER, key).or_else(|| lookup(ANYWHERE, key))
}

fn is_number_token(token: &str) -> bool {
    let core = token.trim_start_matches('(');
    !core.is_empty()
        && core.chars().next().is_some_and(|c| c.is_ascii_digit())
        && core
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '/' | '-'))
        && core.chars().last().is_some_and(|c| c.is_ascii_digit())
}

fn digits(text: &str) -> String {
    text.chars().filter(|c| c.is_numeric()).collect()
}

/// One whitespace-separated piece: separator before it and its text.
struct Piece {
    sep: String,
    text: String,
}

fn pieces(text: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut sep = String::new();
    let mut word = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !word.is_empty() {
                out.push(Piece {
                    sep: std::mem::take(&mut sep),
                    text: std::mem::take(&mut word),
                });
            }
            sep.push(ch);
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() || !sep.is_empty() {
        out.push(Piece { sep, text: word });
    }
    out
}

fn split_trail(token: &str) -> (&str, &str) {
    let core = token.trim_end_matches(TRAIL);
    (core, &token[core.len()..])
}

/// Splits a glued `<number><unit>` token (`5mg`, `120/80mmHg`, `37°C`) into
/// number and canonical unit, or `None`.
fn split_glued(core: &str) -> Option<(String, &'static str)> {
    let open = if core.starts_with('(') { "(" } else { "" };
    let body = &core[open.len()..];
    if !body.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let num_end = body
        .char_indices()
        .find(|&(_, c)| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '/')))
        .map(|(i, _)| i)?;
    let (num, unit) = body.split_at(num_end);
    if !num.chars().last().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let canonical = unit_after_number(unit)?;
    Some((format!("{open}{num}"), canonical))
}

/// Applies the formatter. Deterministic, idempotent, digit-preserving
/// (fail-closed).
pub fn format_scientific(text: &str) -> String {
    let input = pieces(text);
    let mut out: Vec<Piece> = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let piece = &input[i];
        let (core, trail) = split_trail(&piece.text);
        let prev_is_number = out.last().is_some_and(|p| {
            is_number_token(split_trail(&p.text).0) && split_trail(&p.text).1.is_empty()
        });

        // "98 %" → "98%"
        if core == "%" && prev_is_number && !piece.sep.contains('\n') {
            if let Some(last) = out.last_mut() {
                last.text.push('%');
                last.text.push_str(trail);
            }
            i += 1;
            continue;
        }
        // "120/80 mm Hg" → "120/80 mmHg"
        if prev_is_number
            && core.eq_ignore_ascii_case("mm")
            && trail.is_empty()
            && let Some(next) = input.get(i + 1)
            && !next.sep.contains('\n')
        {
            let (ncore, ntrail) = split_trail(&next.text);
            if ncore.eq_ignore_ascii_case("hg") {
                out.push(Piece {
                    sep: piece.sep.clone(),
                    text: format!("mmHg{ntrail}"),
                });
                i += 2;
                continue;
            }
        }
        // Glued number+unit.
        if let Some((num, unit)) = split_glued(core) {
            out.push(Piece {
                sep: piece.sep.clone(),
                text: num,
            });
            out.push(Piece {
                sep: " ".to_string(),
                text: format!("{unit}{trail}"),
            });
            i += 1;
            continue;
        }
        // Unit right after a number, or a compound unit / fixed symbol.
        let canonical = if prev_is_number {
            unit_after_number(core)
        } else {
            lookup(ANYWHERE, core)
        };
        let text = match canonical {
            Some(c) => format!("{c}{trail}"),
            None => piece.text.clone(),
        };
        out.push(Piece {
            sep: piece.sep.clone(),
            text,
        });
        i += 1;
    }
    let mut result = String::with_capacity(text.len() + 8);
    for p in &out {
        result.push_str(&p.sep);
        result.push_str(&p.text);
    }
    if digits(&result) != digits(text) {
        return text.to_string();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_and_case() {
        assert_eq!(format_scientific("BP 120/80mmHg"), "BP 120/80 mmHg");
        assert_eq!(format_scientific("SpO2 98 %"), "SpO2 98%");
        assert_eq!(format_scientific("glucose 110 mg/dl"), "glucose 110 mg/dL");
        assert_eq!(format_scientific("500 ml"), "500 mL");
    }
}
