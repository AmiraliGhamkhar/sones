//! Rule-audit lint (Step 1, 2026-12), run in CI with `cargo test`.
//!
//! Complements `tests/style_lint.rs` (how targets are *written*) with checks
//! on what rules *match* and whether they are safe to apply, over
//! `data/corrections.toml` and `data/asr_corrections.toml`, configured by
//! `data/rule_audit_lint.toml`. Audit record: `docs/rule-audit-2026-12.md`.
//!
//! * **Duplicate sources**: two rules whose sources are the same once
//!   normalized and ZWNJ ≡ space (the matcher treats them as one source).
//! * **Conflicting targets**: such duplicates with different targets (the
//!   `نرمال سالین` → normal saline / `نرمال‌سالین` → NS class).
//! * **Short targets from single words**: a one- or two-character target
//!   (`HR`, `IV`, `T`) triggered by a single word must be on the reviewed
//!   list, and no default-applied short-target rule may match an everyday
//!   word from `common_words` (directly or through a generated
//!   no-separator spelling).
//! * **Fidelity**: every applied rule keeps its source's numbers, units,
//!   digit identifiers and negation cues (no rule is refused by
//!   `fidelity::rule_preserves_fidelity`).
//!
//! The last test proves each check fires on a known-bad example.

use std::collections::{BTreeMap, BTreeSet};

use sones::processing::NormalizeOptions;
use sones::processing::fidelity::rule_preserves_fidelity;
use sones::processing::fst::source_variants;
use sones::processing::terminology::{TerminologyEngine, builtin_rule_tables, parse_rules};

#[derive(serde::Deserialize)]
struct AuditConfig {
    common_words: Vec<String>,
    reviewed_short_targets: Vec<String>,
}

fn config() -> AuditConfig {
    toml::from_str(include_str!("../data/rule_audit_lint.toml")).unwrap()
}

#[derive(Debug, Clone)]
struct Row {
    file: &'static str,
    source: String,
    target: String,
    /// Applied with the default configuration.
    default_applied: bool,
    /// Applied when context-dependent rules are enabled.
    opt_in_applied: bool,
}

fn rows_from(file: &'static str, tables: &[toml::Table]) -> Vec<Row> {
    parse_rules(tables, &NormalizeOptions::default())
        .unwrap()
        .into_iter()
        .map(|r| {
            let blocked = r.dangerous || r.category == "unsafe";
            Row {
                file,
                source: r.source,
                target: r.target,
                default_applied: !blocked && !r.requires_context,
                opt_in_applied: !blocked,
            }
        })
        .collect()
}

fn all_rows() -> Vec<Row> {
    let mut rows = rows_from("corrections.toml", &builtin_rule_tables().unwrap());
    rows.extend(rows_from(
        "asr_corrections.toml",
        &sones::processing::asr_correction_tables().unwrap(),
    ));
    // v0.3.0: rules derived from data/medical_lexicon.toml obey the same lint.
    rows.extend(rows_from(
        "medical_lexicon.toml",
        &sones::processing::lexicon::builtin_rule_tables().unwrap(),
    ));
    rows
}

fn canonical(source: &str) -> String {
    source.replace('\u{200c}', " ")
}

fn is_short(target: &str) -> bool {
    target.chars().count() <= 2
}

/// Exact or ZWNJ≡space duplicate sources within one file.
fn duplicate_sources(rows: &[Row]) -> Vec<String> {
    let mut by_key: BTreeMap<(&str, String), Vec<&Row>> = BTreeMap::new();
    for row in rows {
        by_key
            .entry((row.file, canonical(&row.source)))
            .or_default()
            .push(row);
    }
    by_key
        .into_iter()
        .filter(|(_, group)| group.len() > 1)
        .map(|((file, key), group)| {
            let targets: BTreeSet<&str> = group.iter().map(|r| r.target.as_str()).collect();
            format!("{file}: {key:?} x{} -> {targets:?}", group.len())
        })
        .collect()
}

/// Duplicate sources whose targets differ.
fn conflicting_targets(rows: &[Row]) -> Vec<String> {
    let mut by_key: BTreeMap<(&str, String), BTreeSet<&str>> = BTreeMap::new();
    for row in rows.iter().filter(|r| r.opt_in_applied) {
        by_key
            .entry((row.file, canonical(&row.source)))
            .or_default()
            .insert(row.target.as_str());
    }
    by_key
        .into_iter()
        .filter(|(_, targets)| targets.len() > 1)
        .map(|((file, key), targets)| format!("{file}: {key:?} -> {targets:?}"))
        .collect()
}

/// Short targets reached from a single word that is not reviewed, and
/// default-applied short targets reached from an everyday word.
fn short_target_violations(rows: &[Row], cfg: &AuditConfig) -> Vec<String> {
    let reviewed: BTreeSet<&str> = cfg
        .reviewed_short_targets
        .iter()
        .map(String::as_str)
        .collect();
    let common: BTreeSet<&str> = cfg.common_words.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for row in rows
        .iter()
        .filter(|r| r.opt_in_applied && is_short(&r.target))
    {
        for spelling in source_variants(&row.source) {
            if row.default_applied && common.contains(spelling.as_str()) {
                out.push(format!(
                    "{}: everyday word {spelling:?} -> {:?}",
                    row.file, row.target
                ));
            }
            if !spelling.contains(' ') && !reviewed.contains(spelling.as_str()) {
                out.push(format!(
                    "{}: single word {spelling:?} -> {:?} is not on reviewed_short_targets",
                    row.file, row.target
                ));
            }
        }
    }
    out
}

/// Applied rules whose target changes numbers, units, digit identifiers or
/// negation cues of the source.
fn fidelity_violations(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .filter(|r| r.opt_in_applied && !rule_preserves_fidelity(&r.source, &r.target))
        .map(|r| format!("{}: {:?} -> {:?}", r.file, r.source, r.target))
        .collect()
}

#[test]
fn no_duplicate_sources_after_separator_canonicalization() {
    let dups = duplicate_sources(&all_rows());
    // ZWNJ / space copies of one source are redundant since Step 1 (the
    // matcher treats them alike). They are tolerated only with identical
    // targets; the count may only go down.
    let conflicts = conflicting_targets(&all_rows());
    assert!(conflicts.is_empty(), "conflicting targets: {conflicts:#?}");
    assert!(
        dups.len() <= REDUNDANT_ZWNJ_COPIES,
        "new duplicate sources ({}): {dups:#?}",
        dups.len()
    );
}

/// Same-target ZWNJ/space duplicate pairs inherited from the reference rule
/// table (harmless; the matcher dedupes them). Lower this when removing them.
const REDUNDANT_ZWNJ_COPIES: usize = 96;

#[test]
fn engines_load_without_conflicts_or_fidelity_refusals() {
    for context in [false, true] {
        let mut engine = TerminologyEngine::new(NormalizeOptions::default(), context);
        let mut raw = builtin_rule_tables().unwrap();
        raw.extend(sones::processing::lexicon::builtin_rule_tables().unwrap());
        let loaded = engine.load(&raw).unwrap();
        assert!(
            loaded.load_result.conflicts.is_empty(),
            "context={context}: {:?}",
            loaded.load_result.conflicts
        );
        assert!(
            loaded.fidelity_rejected.is_empty(),
            "context={context}: {:?}",
            loaded.fidelity_rejected
        );
    }
}

#[test]
fn short_targets_are_never_triggered_by_unreviewed_single_words() {
    let violations = short_target_violations(&all_rows(), &config());
    assert!(violations.is_empty(), "{violations:#?}");
}

#[test]
fn every_applied_rule_preserves_fidelity() {
    let violations = fidelity_violations(&all_rows());
    assert!(violations.is_empty(), "{violations:#?}");
}

#[test]
fn audited_rules_stay_fixed() {
    let rows = all_rows();
    let find = |source: &str| -> Vec<&Row> {
        rows.iter()
            .filter(|r| r.file == "corrections.toml" && canonical(&r.source) == canonical(source))
            .collect()
    };
    for removed in [
        "Joint حیف",
        "مفصل حیف",
        "V/S فوتیدار",
        "تعویض کامل Joint حیف",
    ] {
        assert!(find(removed).is_empty(), "{removed:?} is back");
    }
    // Owner decision: spoken «نرمال سالین» -> normal saline; NS only from «ان اس».
    let saline: Vec<&str> = find("نرمال سالین")
        .iter()
        .map(|r| r.target.as_str())
        .collect();
    assert_eq!(saline, ["normal saline"]);
    let ns: Vec<&str> = find("ان اس").iter().map(|r| r.target.as_str()).collect();
    assert_eq!(ns, ["NS"]);
    assert!(
        rows.iter()
            .filter(|r| r.target == "NS")
            .all(|r| canonical(&r.source) == "ان اس"),
        "NS must only come from «ان اس»"
    );
    // Creatine is not creatinine.
    for row in find("کراتین") {
        assert_ne!(row.target, "Cr");
        assert!(!row.target.to_lowercase().contains("creatinine"));
    }
    // SC stays (owner exception, style guide §4).
    assert!(rows.iter().any(|r| r.target == "SC" && r.default_applied));
}

#[test]
fn audit_checks_fire_on_known_bad_examples() {
    let row = |source: &str, target: &str, default_applied: bool| Row {
        file: "corrections.toml",
        source: source.to_string(),
        target: target.to_string(),
        default_applied,
        opt_in_applied: true,
    };
    let cfg = config();
    // Duplicate + conflict through ZWNJ ≡ space.
    let bad = vec![
        row("نرمال سالین", "normal saline", true),
        row("نرمال\u{200c}سالین", "NS", true),
    ];
    assert_eq!(duplicate_sources(&bad).len(), 1);
    assert_eq!(conflicting_targets(&bad).len(), 1);
    // Everyday single word -> two-letter target.
    let bad = vec![row("نبض", "HR", true)];
    let v = short_target_violations(&bad, &cfg);
    assert!(v.iter().any(|m| m.contains("everyday word")), "{v:?}");
    assert!(v.iter().any(|m| m.contains("not on reviewed")), "{v:?}");
    // Opt-in single word not reviewed.
    let bad = vec![row("خونریزی", "Bl", false)];
    assert_eq!(short_target_violations(&bad, &cfg).len(), 1);
    // A generated joined spelling equal to an everyday word.
    let bad = vec![row("ا نس", "NS", true)];
    let v = short_target_violations(&bad, &cfg);
    assert!(v.iter().any(|m| m.contains("\"انس\"")), "{v:?}");
    // Fidelity: dropped negation, changed number.
    let bad = vec![
        row("عدم پیگیری", "DS", true),
        row("دکستروز 5 درصد در آب", "D10W", true),
    ];
    assert_eq!(fidelity_violations(&bad).len(), 2);
}
