//! Real-speech evaluation tooling (`sones eval ...`).
//!
//! Everything the owner needs to record consented, read clinical speech and
//! turn it into trustworthy numbers, offline:
//!
//! * [`script`] — the evaluation script (`data/eval/script.tsv`, invented
//!   sentences only), the negative controls (`data/eval/controls.tsv`) and
//!   the medical-term lexicon (`data/eval/medical_terms.txt`), embedded in
//!   the binary so an installed `sones.exe` works without the repository;
//! * [`split`] — the deterministic dev/test split: sentences are stratified
//!   by category with a stable hash, and every **speaker** belongs to
//!   exactly one split, so a test speaker's voice is never seen while
//!   tuning;
//! * [`manifest`] — the recording manifest (CSV next to the recordings) and
//!   its integrity checks;
//! * [`record`] — `sones eval record`: one sentence at a time, 16 kHz mono
//!   WAV through the app's own capture chain, saved outside the repository;
//! * [`metrics`] — WER/CER, medical-term recall/precision, number and dose
//!   exact match, negation preservation and hallucination counts;
//! * [`runner`] / [`report`] — `sones eval run`: the full offline pipeline
//!   (ASR + text processing) over one split, reported as Markdown + JSON.
//!
//! Privacy: reports and logs carry sample ids, counts and timings only —
//! never transcript text, reference text or audio.

pub mod cli;
pub mod manifest;
pub mod metrics;
pub mod record;
pub mod report;
pub mod runner;
pub mod script;
pub mod split;

pub use split::Split;
