//! Medical terminology rewriting with clinical-safety guardrails.
//!
//! Ported from the reference implementation
//! (<https://github.com/AmiraliGhamkhar/deepgram-fa-speech> @ `95c36d6c`,
//! `medical_stt/processing/terminology.py`) wrapping [`super::fst`] with the
//! categorized rule metadata from `data/corrections.toml`:
//!
//! * `unsafe`/`dangerous` rules are never applied.
//! * `context_dependent` rules are opt-in (disabled by default) because
//!   their source is a common word that is only unambiguous with extra
//!   context this system does not have.
//! * Numeric expressions are protected except inside explicit
//!   digit-preserving rules (`numeric_in_source`).
//! * Recognized negation phrases ([`super::negation`]) are never rewritten.
//!
//! Principle: if uncertain, preserve the original transcript rather than
//! inventing or forcing a medical abbreviation. Every transformation is
//! deterministic and auditable; no generative rewriting.

use crate::processing::fidelity::rule_preserves_fidelity;
use crate::processing::fst::{DeterministicFST, LoadResult, Rule};
use crate::processing::negation::find_negation_spans;
use crate::processing::normalize::{NormalizeOptions, normalize_with};
use crate::processing::numbers::find_numeric_spans;

/// Categories applied without opt-in.
pub const SAFE_CATEGORIES: &[&str] = &[
    "safe_lexical",
    "abbreviation_expansion",
    "specialty_terminology",
];
/// Categories applied only with explicit opt-in.
pub const OPT_IN_CATEGORIES: &[&str] = &["context_dependent"];
/// Categories never applied.
pub const BLOCKED_CATEGORIES: &[&str] = &["unsafe"];

/// Rule-load errors (reference `ConfigError` messages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleLoadError {
    /// `numeric_in_source` present but not a boolean.
    NumericInSourceNotBoolean,
    /// Source normalizes to nothing.
    EmptySource,
    /// Digit sequences of source and target differ.
    DigitSequenceMismatch,
    /// Digit-bearing source without `numeric_in_source: true`.
    NumericSourceRequiresFlag,
}

impl std::fmt::Display for RuleLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NumericInSourceNotBoolean => {
                write!(f, "terminology numeric_in_source must be a boolean")
            }
            Self::EmptySource => {
                write!(f, "terminology rule source normalizes to an empty string")
            }
            Self::DigitSequenceMismatch => write!(
                f,
                "numeric_in_source requires identical digit sequences in source and target"
            ),
            Self::NumericSourceRequiresFlag => {
                write!(
                    f,
                    "terminology rule with a numeric span requires numeric_in_source: true"
                )
            }
        }
    }
}

impl std::error::Error for RuleLoadError {}

/// A parsed terminology rule (reference `TerminologyRule`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminologyRule {
    /// Normalized source phrase as it may be dictated.
    pub source: String,
    /// Normalized target text.
    pub target: String,
    /// Rule category (see [`SAFE_CATEGORIES`] and friends).
    pub category: String,
    /// Confidence label from the rule table.
    pub confidence: String,
    /// Opt-in rule (inactive unless context-dependent rules are enabled).
    pub requires_context: bool,
    /// Never applied automatically.
    pub dangerous: bool,
    /// Reviewed digit-preserving rule.
    pub numeric_in_source: bool,
    /// Overlap tie-break priority (optional `priority` key, default 0).
    pub priority: i32,
}

/// Parse raw rule dicts (one `toml::Table` per rule) into normalized
/// [`TerminologyRule`]s, tolerating the legacy flat `{from, to}` shape
/// (treated as `specialty_terminology`/high confidence, never dangerous).
///
/// Both sides are normalized at parse time: every transcript reaching the
/// FST has already been normalized, so a raw Arabic-yeh source would never
/// match, and a raw target would inject non-normalized text back into the
/// pipeline. Digit-run validation uses the same canonical representation on
/// both sides.
pub fn parse_rules(
    raw_items: &[toml::Table],
    options: &NormalizeOptions,
) -> Result<Vec<TerminologyRule>, RuleLoadError> {
    let mut rules = Vec::new();
    for item in raw_items {
        let src = item
            .get("from")
            .or_else(|| item.get("source"))
            .and_then(|v| v.as_str());
        let tgt = item
            .get("to")
            .or_else(|| item.get("target"))
            .and_then(|v| v.as_str());
        let (Some(src), Some(tgt)) = (src, tgt) else {
            continue;
        };
        let numeric_in_source = match item.get("numeric_in_source") {
            Some(toml::Value::Boolean(b)) => *b,
            Some(_) => return Err(RuleLoadError::NumericInSourceNotBoolean),
            None => false,
        };
        let normalized_source = normalize_with(src, options);
        let normalized_target = normalize_with(tgt, options);
        if normalized_source.is_empty() {
            return Err(RuleLoadError::EmptySource);
        }
        let source_digits = digit_runs(&normalized_source);
        let target_digits = digit_runs(&normalized_target);
        if numeric_in_source {
            // v0.3.0: a digit-free source that is wholly one protected
            // frequency code (`QD`, `qod`, `prn`, numbers::pat_frequency_code)
            // may be written in its approved form (`daily`) by a reviewed
            // rule; anything that carries digits must keep them exactly.
            let whole_code = source_digits.is_empty()
                && target_digits.is_empty()
                && is_whole_numeric_span(&normalized_source);
            if !whole_code && (source_digits.is_empty() || source_digits != target_digits) {
                return Err(RuleLoadError::DigitSequenceMismatch);
            }
        } else if !find_numeric_spans(&normalized_source).is_empty() {
            return Err(RuleLoadError::NumericSourceRequiresFlag);
        }
        let mut category = item
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("specialty_terminology")
            .to_string();
        if !SAFE_CATEGORIES.contains(&category.as_str())
            && !OPT_IN_CATEGORIES.contains(&category.as_str())
            && !BLOCKED_CATEGORIES.contains(&category.as_str())
        {
            // Unknown category: the cautious reference behavior is opt-in.
            category = "context_dependent".to_string();
        }
        let requires_context = item
            .get("requires_context")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| OPT_IN_CATEGORIES.contains(&category.as_str()));
        let dangerous = item
            .get("dangerous")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| BLOCKED_CATEGORIES.contains(&category.as_str()));
        let priority = item
            .get("priority")
            .and_then(|v| v.as_integer())
            .unwrap_or(0) as i32;
        let confidence = item
            .get("confidence")
            .and_then(|v| v.as_str())
            .unwrap_or("high")
            .to_string();
        rules.push(TerminologyRule {
            source: normalized_source,
            target: normalized_target,
            category,
            confidence,
            requires_context,
            dangerous,
            numeric_in_source,
            priority,
        });
    }
    Ok(rules)
}

/// True when the whole of `text` is one protected numeric span (a frequency
/// code such as `QD` or `PRN`).
pub fn is_whole_numeric_span(text: &str) -> bool {
    let spans = find_numeric_spans(text);
    spans.len() == 1 && spans[0].start == 0 && spans[0].end == text.len()
}

/// `\d+` runs of the text (Unicode decimal digits).
fn digit_runs(text: &str) -> Vec<String> {
    let mut runs = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() || matches!(ch, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}') {
            current.push(ch);
        } else if !current.is_empty() {
            runs.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        runs.push(current);
    }
    runs
}

/// Result of [`TerminologyEngine::load`] with skip accounting.
#[derive(Debug, Default, Clone)]
pub struct EngineLoad {
    /// FST load result (active rules only).
    pub load_result: LoadResult,
    /// `unsafe`/`dangerous` rules skipped.
    pub skipped_dangerous: usize,
    /// Context-dependent rules skipped (opt-out).
    pub skipped_context: usize,
    /// Active rules refused because their target does not preserve the
    /// numbers, units, digit identifiers or negations of their source
    /// ([`crate::processing::fidelity::rule_preserves_fidelity`]).
    pub fidelity_rejected: Vec<(String, String)>,
}

/// Applies safe terminology rewriting to normalized transcripts.
pub struct TerminologyEngine {
    /// Opt-in switch for `context_dependent` rules (default: off).
    pub enable_context_dependent: bool,
    /// Bilingual term style: Persian→Latin rules keep the dictated Persian
    /// and add the Latin term in parentheses (default: off = replace).
    pub gloss: bool,
    options: NormalizeOptions,
    fst: DeterministicFST,
    all_rules: Vec<TerminologyRule>,
    active_rules: Vec<TerminologyRule>,
}

impl TerminologyEngine {
    /// New engine with the given normalization style and context opt-in.
    pub fn new(options: NormalizeOptions, enable_context_dependent: bool) -> Self {
        Self {
            enable_context_dependent,
            gloss: false,
            options,
            fst: DeterministicFST::new(),
            all_rules: Vec::new(),
            active_rules: Vec::new(),
        }
    }

    /// Loads (replacing, never unioning) the rule set.
    pub fn load(&mut self, raw_items: &[toml::Table]) -> Result<EngineLoad, RuleLoadError> {
        self.all_rules = parse_rules(raw_items, &self.options)?;
        let mut fidelity_rejected = Vec::new();
        self.active_rules = self
            .all_rules
            .iter()
            .filter(|r| self.is_active(r))
            .filter(|r| {
                let keep = rule_preserves_fidelity(&r.source, &r.target);
                if !keep {
                    fidelity_rejected.push((r.source.clone(), r.target.clone()));
                }
                keep
            })
            .cloned()
            .collect();
        let skipped_dangerous = self.all_rules.iter().filter(|r| r.dangerous).count();
        let skipped_context = self
            .all_rules
            .iter()
            .filter(|r| r.requires_context && !r.dangerous && !self.enable_context_dependent)
            .count();
        // Reload on a fresh FST so `apply()` can never use rules this load
        // does not report (reference single-use `DeterministicFST.load`).
        self.fst = DeterministicFST::new();
        let load_result = self.fst.load(
            self.active_rules
                .iter()
                .map(|r| Rule {
                    source: r.source.clone(),
                    target: r.target.clone(),
                    numeric_in_source: r.numeric_in_source,
                    priority: r.priority,
                })
                .collect(),
        );
        Ok(EngineLoad {
            load_result,
            skipped_dangerous,
            skipped_context,
            fidelity_rejected,
        })
    }

    fn is_active(&self, rule: &TerminologyRule) -> bool {
        if rule.dangerous || BLOCKED_CATEGORIES.contains(&rule.category.as_str()) {
            return false;
        }
        if rule.requires_context && !self.enable_context_dependent {
            return false;
        }
        true
    }

    /// Active rule count (reference `rule_count`).
    pub fn rule_count(&self) -> usize {
        self.active_rules.len()
    }

    /// The active (applied) rules.
    pub fn active_rules(&self) -> &[TerminologyRule] {
        &self.active_rules
    }

    /// Total parsed rule count (reference `total_rule_count`).
    pub fn total_rule_count(&self) -> usize {
        self.all_rules.len()
    }

    /// Rewrites `text`, protecting negation, numeric and caller-provided
    /// spans. Word boundaries are required (see [`super::fst`]).
    pub fn apply(&self, text: &str, protected_ranges: &[(usize, usize)]) -> String {
        if text.is_empty() {
            return text.to_string();
        }
        let numeric: Vec<(usize, usize)> = find_numeric_spans(text)
            .into_iter()
            .map(|s| (s.start, s.end))
            .collect();
        // Negation and caller-provided spans are never eligible for the
        // numeric-in-source exception.
        let mut protected = find_negation_spans(text);
        protected.extend_from_slice(protected_ranges);
        self.fst
            .apply_styled(text, &protected, true, &numeric, self.gloss)
    }

    /// [`Self::apply`] keeping only the replacements `accept` approves (see
    /// [`DeterministicFST::apply_selective`]). Returns the text and the
    /// number of replacements reverted.
    pub fn apply_selective(&self, text: &str, accept: &dyn Fn(&str) -> bool) -> (String, usize) {
        if text.is_empty() {
            return (text.to_string(), 0);
        }
        let numeric: Vec<(usize, usize)> = find_numeric_spans(text)
            .into_iter()
            .map(|s| (s.start, s.end))
            .collect();
        let protected = find_negation_spans(text);
        self.fst
            .apply_selective_styled(text, &protected, true, &numeric, self.gloss, accept)
    }
}

/// The built-in rule table (`data/corrections.toml`: the 835 rules ported
/// from the reference repository, style-fixed in Phase 5, minus 3 garbage or
/// duplicate sources, plus the 22-rule nursing domain set: 854 rules; the
/// Step 1 audit removed 14 and added 1: 841 rules,
/// `docs/rule-audit-2026-12.md`).
pub const BUILTIN_RULES_TOML: &str = include_str!("../../data/corrections.toml");

/// Parses the built-in rule table into raw rule dicts.
pub fn builtin_rule_tables() -> Result<Vec<toml::Table>, String> {
    let doc: toml::Table =
        toml::from_str(BUILTIN_RULES_TOML).map_err(|e| format!("corrections.toml: {e}"))?;
    let rules = doc
        .get("rules")
        .and_then(|v| v.as_array())
        .ok_or("corrections.toml: missing [[rules]]")?;
    Ok(rules.iter().filter_map(|v| v.as_table().cloned()).collect())
}
