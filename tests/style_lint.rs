//! Rule-table style lint (Phase 5), run in CI with `cargo test`.
//!
//! Enforces `docs/medical-style-guide.md` over `data/corrections.toml` and
//! `data/asr_corrections.toml`, configured by `data/style_lint.toml`:
//!
//! * generic drugs (INN), anatomy and common nouns are lowercase: a
//!   Title-case target word must be an allowlisted eponym, brand or approved
//!   abbreviation;
//! * no applied rule targets an ISMP error-prone form (`U`, `QD`, `BD`,
//!   drug-name abbreviations such as `DZP`), a trailing zero (`5.0`) or a
//!   naked decimal (`.5`); `unsafe`/`dangerous` rules are exempt because they
//!   never apply;
//! * no non-canonical unit spelling in a target (`ml`, `mg/dl`, `mmhg`);
//! * no duplicate (normalized) sources and no case-conflicting targets
//!   (`CR` vs `Cr`);
//! * no garbage sources (a token welding Persian and Latin letters, an empty
//!   source, a source identical to its target).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sones::processing::normalize::normalize;
use sones::processing::terminology::builtin_rule_tables;

#[derive(serde::Deserialize)]
struct LintConfig {
    capitalized_words: Vec<String>,
    capitalized_phrases: Vec<String>,
    banned_tokens: Vec<String>,
    owner_exceptions: Vec<String>,
    noncanonical_units: Vec<String>,
}

fn config() -> LintConfig {
    toml::from_str(include_str!("../data/style_lint.toml")).unwrap()
}

#[derive(Debug, Clone)]
struct RuleRow {
    file: &'static str,
    from: String,
    to: String,
    applied: bool,
    /// `keep = true`: a reviewed blocker rule that writes its source as
    /// dictated so a shorter rule cannot split it (v0.3.1: «پی او تو»).
    keep: bool,
}

fn rows_from(file: &'static str, tables: Vec<toml::Table>) -> Vec<RuleRow> {
    tables
        .into_iter()
        .filter_map(|t| {
            let from = t.get("from")?.as_str()?.to_string();
            let to = t.get("to")?.as_str()?.to_string();
            let category = t
                .get("category")
                .and_then(|v| v.as_str())
                .unwrap_or("specialty_terminology");
            let dangerous = t
                .get("dangerous")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let keep = t.get("keep").and_then(|v| v.as_bool()).unwrap_or(false);
            Some(RuleRow {
                file,
                from,
                to,
                applied: category != "unsafe" && !dangerous,
                keep,
            })
        })
        .collect()
}

fn all_rows() -> Vec<RuleRow> {
    let mut rows = rows_from("corrections.toml", builtin_rule_tables().unwrap());
    rows.extend(rows_from(
        "asr_corrections.toml",
        sones::processing::asr_correction_tables().unwrap(),
    ));
    // v0.3.0: rules derived from data/medical_lexicon.toml obey the same lint.
    rows.extend(rows_from(
        "medical_lexicon.toml",
        sones::processing::lexicon::builtin_rule_tables().unwrap(),
    ));
    rows
}

fn is_persian_letter(c: char) -> bool {
    sones::processing::cleanup::is_persian_letter(c)
}

fn latin_words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .collect()
}

fn is_title_case(word: &str) -> bool {
    let mut chars = word.chars();
    word.len() >= 2
        && chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_lowercase())
}

fn tokens(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .map(|t| t.trim_end_matches([',', ';', ':', ')']))
        .collect()
}

/// Every violation of one rule (target-side checks apply to applied rules).
fn target_violations(cfg: &LintConfig, row: &RuleRow) -> Vec<String> {
    let mut out = Vec::new();
    if !row.applied {
        return out;
    }
    let target = row.to.as_str();
    if !cfg.capitalized_phrases.iter().any(|p| p == target) {
        for word in latin_words(target) {
            if is_title_case(word) && !cfg.capitalized_words.iter().any(|w| w == word) {
                out.push(format!(
                    "capitalized common noun/INN `{word}` in `{target}` (lowercase it, or allowlist an eponym/brand)"
                ));
            }
        }
    }
    for token in tokens(target) {
        if cfg.banned_tokens.iter().any(|b| b == token)
            && !cfg.owner_exceptions.iter().any(|e| e == token)
        {
            out.push(format!("ISMP/style-banned form `{token}` in `{target}`"));
        }
        let chars: Vec<char> = token.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            // Naked decimal: ".5"
            if c == '.'
                && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())
                && (i == 0 || !chars[i - 1].is_ascii_digit())
            {
                out.push(format!(
                    "naked decimal (needs a leading zero) in `{target}`"
                ));
            }
            // Trailing zero: "5.0", "5.00" not followed by another digit.
            if c == '.' && i > 0 && chars[i - 1].is_ascii_digit() {
                let rest: String = chars[i + 1..]
                    .iter()
                    .take_while(|d| d.is_ascii_digit())
                    .collect();
                if !rest.is_empty() && rest.chars().all(|d| d == '0') {
                    out.push(format!("trailing zero in `{target}`"));
                }
            }
        }
        if cfg
            .noncanonical_units
            .iter()
            .any(|u| !u.contains(' ') && u == token)
        {
            out.push(format!("non-canonical unit `{token}` in `{target}`"));
        }
    }
    for unit in cfg.noncanonical_units.iter().filter(|u| u.contains(' ')) {
        if target.contains(unit.as_str()) {
            out.push(format!("non-canonical unit `{unit}` in `{target}`"));
        }
    }
    out
}

/// Source-side checks (all rules, applied or not).
fn source_violations(row: &RuleRow) -> Vec<String> {
    let mut out = Vec::new();
    if normalize(&row.from).is_empty() {
        out.push("empty source".to_string());
    }
    if normalize(&row.from) == normalize(&row.to) && !row.keep {
        out.push(format!("source equals target `{}`", row.from));
    }
    for token in row.from.split_whitespace() {
        let persian = token.chars().any(is_persian_letter);
        let latin = token.chars().any(|c| c.is_ascii_alphabetic());
        if persian && latin {
            out.push(format!(
                "garbage source token `{token}` welds Persian and Latin"
            ));
        }
    }
    out
}

/// Table-wide checks: duplicate normalized sources, case-conflicting targets.
fn table_violations(rows: &[RuleRow]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashMap<(String, &str), &RuleRow> = HashMap::new();
    for row in rows {
        let key = (normalize(&row.from), row.file);
        if let Some(prev) = seen.get(&key) {
            out.push(format!(
                "duplicate source `{}` in {} (targets `{}` and `{}`)",
                row.from, row.file, prev.to, row.to
            ));
        } else {
            seen.insert(key, row);
        }
    }
    let phrases = config().capitalized_phrases;
    let mut spellings: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for row in rows
        .iter()
        .filter(|r| r.applied && !phrases.contains(&r.to))
    {
        for token in tokens(&row.to) {
            if token.chars().any(|c| c.is_ascii_alphabetic()) {
                spellings
                    .entry(token.to_lowercase())
                    .or_default()
                    .insert(token.to_string());
            }
        }
    }
    for (key, forms) in spellings {
        if forms.len() > 1 {
            out.push(format!("case-conflicting targets for `{key}`: {forms:?}"));
        }
    }
    out
}

fn lint(rows: &[RuleRow]) -> Vec<String> {
    let cfg = config();
    let mut out = Vec::new();
    for row in rows {
        for v in target_violations(&cfg, row)
            .into_iter()
            .chain(source_violations(row))
        {
            out.push(format!("{}: «{}» -> `{}`: {v}", row.file, row.from, row.to));
        }
    }
    out.extend(table_violations(rows));
    out
}

#[test]
fn shipped_rule_tables_pass_the_style_lint() {
    let violations = lint(&all_rows());
    assert!(
        violations.is_empty(),
        "{} style violations:\n{}",
        violations.len(),
        violations.join("\n")
    );
}

fn row(from: &str, to: &str) -> RuleRow {
    RuleRow {
        file: "test",
        from: from.to_string(),
        to: to.to_string(),
        applied: true,
        keep: false,
    }
}

#[test]
fn lint_catches_each_violation_kind() {
    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[("آسپرین", "Aspirin")], "capitalized"),
        (&[("آرنج", "Elbow")], "capitalized"),
        (&[("دو بار در روز", "BD")], "banned"),
        (&[("دیازپام", "DZP")], "banned"),
        (&[("واحد", "U")], "banned"),
        (&[("روزانه", "QD")], "banned"),
        (&[("پنج", "5.0 mg")], "trailing zero"),
        (&[("نیم", ".5 mg")], "naked decimal"),
        (&[("میلی لیتر", "ml")], "non-canonical"),
        (&[("میلی متر جیوه", "mm Hg")], "non-canonical"),
        (&[("آنزیمهای Heartی", "cardiac enzymes")], "garbage"),
        (
            &[("کراتینین", "Cr"), ("قلبی تنفسی", "CR")],
            "case-conflicting",
        ),
        (&[("قلب", "heart"), ("قلب", "cardiac")], "duplicate"),
    ];
    for (rules, expect) in cases {
        let rows: Vec<RuleRow> = rules.iter().map(|(f, t)| row(f, t)).collect();
        let violations = lint(&rows);
        assert!(
            violations.iter().any(|v| v.contains(expect)),
            "{rules:?}: expected `{expect}`, got {violations:?}"
        );
    }
}

#[test]
fn lint_allows_eponyms_brands_abbreviations_and_exempts_unsafe_rules() {
    let ok = [
        ("آشیل", "Achilles tendon"),
        ("فولی", "Foley"),
        ("بتادین", "Betadine"),
        ("هموگلوبین ای وان سی", "HbA1c"),
        ("کراتینین", "Cr"),
        ("مقیاس سقوط مورس", "Morse Fall Scale"),
        ("زیر جلدی", "SC"),
        ("دو بار در روز", "q12h"),
        ("بی آی دی", "BID"),
        ("آسپرین", "aspirin"),
    ];
    let rows: Vec<RuleRow> = ok.iter().map(|(f, t)| row(f, t)).collect();
    assert_eq!(lint(&rows), Vec::<String>::new());
    let mut unsafe_rule = row("کاهش", "DC");
    unsafe_rule.applied = false;
    assert_eq!(lint(&[unsafe_rule]), Vec::<String>::new());
}

#[test]
fn owner_decisions_are_reflected_in_the_shipped_rules() {
    let rows = all_rows();
    let target = |from: &str| -> Option<String> {
        rows.iter()
            .find(|r| r.file == "corrections.toml" && r.from == from)
            .map(|r| r.to.clone())
    };
    // v0.3.1 owner decisions (2026-12-21): twice a day = q12h, once a day =
    // daily; spoken/typed BID stays BID (lexicon «بی آی دی», b.i.d.).
    assert_eq!(target("دو بار در روز").as_deref(), Some("q12h"));
    assert_eq!(target("دوبار در روز").as_deref(), Some("q12h"));
    assert_eq!(target("دو نوبت در روز").as_deref(), Some("q12h"));
    assert_eq!(target("روزی یکبار").as_deref(), Some("daily"));
    assert_eq!(target("روزی یک بار").as_deref(), Some("daily"));
    // «پی او تو» (PO2) is kept as dictated, never SpO2 / «PO تو».
    assert_eq!(target("پی او تو").as_deref(), Some("پی او تو"));
    // a bare «زیرجلدی» is written SC only in context (src/processing/context.rs)
    assert_eq!(target("زیرجلدی"), None);
    assert_eq!(target("زیر جلدی"), None);
    assert_eq!(target("سه بار در روز").as_deref(), Some("TID"));
    assert_eq!(target("چهار بار در روز").as_deref(), Some("QID"));
    assert_eq!(target("دیازپام").as_deref(), Some("diazepam"));
    assert_eq!(target("کراتینین").as_deref(), Some("Cr"));
    assert_eq!(target("آسپرین").as_deref(), Some("aspirin"));
    assert_eq!(
        target("آئورت").as_deref().map(str::to_lowercase),
        target("آئورت")
    );
    assert!(!rows.iter().any(|r| r.from.contains("Heart")));
    for (from, to) in [
        ("جذب و دفع", "I&O"),
        ("مقیاس برادن", "Braden scale"),
        ("مقیاس سقوط مورس", "Morse Fall Scale"),
        ("نندا", "NANDA-I"),
        ("در صورت لزوم", "PRN"),
        ("داخل وریدی", "IV"),
        ("داخل عضلانی", "IM"),
    ] {
        assert_eq!(target(from).as_deref(), Some(to), "{from}");
    }
}
