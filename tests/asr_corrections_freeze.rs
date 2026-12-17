//! Freeze of `data/asr_corrections.toml` (Step 4).
//!
//! The table was tuned on the same synthetic samples it is scored on, so it
//! may only change with real-speech **dev** evidence. Any change to the
//! file must come with a new last entry in
//! `data/eval/asr-corrections-changelog.md` carrying the new fingerprint and
//! the dev-set evidence; test-split reports are never valid evidence.

use std::path::PathBuf;

use sones::eval::runner::{corrections_fingerprint, text_fingerprint};

fn repo(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

struct Entry {
    title: String,
    fingerprint: Option<String>,
    evidence: String,
    dev_report: String,
}

/// Entries under `## Entries`, in file order. Continuation lines (indented)
/// belong to the field above them.
fn entries(changelog: &str) -> Vec<Entry> {
    let body = changelog
        .split_once("\n## Entries")
        .map(|(_, b)| b)
        .unwrap_or("");
    let mut out: Vec<Entry> = Vec::new();
    let mut field: Option<&'static str> = None;
    for raw in body.lines() {
        let line = raw.trim_end();
        if let Some(title) = line.strip_prefix("### ") {
            out.push(Entry {
                title: title.trim().to_string(),
                fingerprint: None,
                evidence: String::new(),
                dev_report: String::new(),
            });
            field = None;
            continue;
        }
        let Some(entry) = out.last_mut() else {
            continue;
        };
        if let Some(rest) = line.strip_prefix("- fingerprint:") {
            entry.fingerprint = Some(rest.trim().trim_matches('`').to_string());
            field = None;
        } else if let Some(rest) = line.strip_prefix("- dev-set evidence:") {
            entry.evidence = rest.trim().to_string();
            field = Some("evidence");
        } else if let Some(rest) = line.strip_prefix("- dev report:") {
            entry.dev_report = rest.trim().to_string();
            field = Some("report");
        } else if line.starts_with("- ") {
            field = None;
        } else if line.starts_with("  ") {
            match field {
                Some("evidence") => {
                    entry.evidence.push(' ');
                    entry.evidence.push_str(line.trim());
                }
                Some("report") => {
                    entry.dev_report.push(' ');
                    entry.dev_report.push_str(line.trim());
                }
                _ => {}
            }
        }
    }
    out
}

#[test]
fn fingerprint_is_stable_across_line_endings() {
    let text = "a = 1\nb = 2\n";
    assert_eq!(
        text_fingerprint(text),
        text_fingerprint("a = 1\r\nb = 2\r\n")
    );
    assert_eq!(text_fingerprint(text).len(), 16);
}

#[test]
fn asr_corrections_changes_are_logged_with_dev_evidence() {
    let changelog = std::fs::read_to_string(repo("data/eval/asr-corrections-changelog.md"))
        .expect("data/eval/asr-corrections-changelog.md must exist");
    let list = entries(&changelog);
    assert!(!list.is_empty(), "changelog has no entries");
    let current = corrections_fingerprint();
    // The embedded copy is the file on disk.
    let on_disk = std::fs::read_to_string(repo("data/asr_corrections.toml")).unwrap();
    assert_eq!(text_fingerprint(&on_disk), current);

    let last = list.last().unwrap();
    assert_eq!(
        last.fingerprint.as_deref(),
        Some(current.as_str()),
        "data/asr_corrections.toml changed (fingerprint {current}) without a matching \
         last entry in data/eval/asr-corrections-changelog.md. Append an entry with \
         `- fingerprint: `{current}``, the change, the dev-set evidence and the dev report. \
         Tune on the dev split only (docs/real-speech-protocol.md)."
    );
    assert!(
        last.evidence.chars().count() >= 20,
        "last changelog entry ({}) needs a `- dev-set evidence:` line describing the dev recordings",
        last.title
    );
    let is_baseline = last.title.contains("baseline");
    if !is_baseline {
        assert!(
            last.dev_report.contains("eval-dev-"),
            "last changelog entry ({}) must name the dev report (`- dev report: eval-dev-<unix>.md`)",
            last.title
        );
    }
    for e in &list {
        assert!(
            e.fingerprint.is_some(),
            "entry {} has no fingerprint",
            e.title
        );
        for text in [&e.evidence, &e.dev_report] {
            assert!(
                !text.contains("eval-test-"),
                "entry {} cites a test-split report; the test split is never tuning evidence",
                e.title
            );
        }
    }
}

#[test]
fn parser_reads_multiline_entries() {
    let doc = "intro\n## Entries\n\n### 2027-01-01 — add x\n- fingerprint: `00000000000000ff`\n- change: x\n- dev-set evidence: seen in S01_quiet_headset_med_001 and\n  S03_ward_laptop_med_001\n- dev report: eval-dev-1800000000.md\n";
    let e = entries(doc);
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].fingerprint.as_deref(), Some("00000000000000ff"));
    assert!(e[0].evidence.ends_with("S03_ward_laptop_med_001"));
    assert_eq!(e[0].dev_report, "eval-dev-1800000000.md");
}
