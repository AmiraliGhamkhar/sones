//! The evaluation script, negative controls and term lexicon.
//!
//! The three data files live in `data/eval/` and are embedded in the
//! binary, so `sones eval record` / `sones eval run` work from an installed
//! build. Every sentence is invented; none describes a real patient.

use std::collections::BTreeSet;

use super::split::{Split, assign_sentence_splits};

/// `data/eval/script.tsv` (embedded).
pub const SCRIPT_TSV: &str = include_str!("../../data/eval/script.tsv");
/// `data/eval/controls.tsv` (embedded).
pub const CONTROLS_TSV: &str = include_str!("../../data/eval/controls.tsv");
/// `data/eval/medical_terms.txt` (embedded).
pub const MEDICAL_TERMS_TXT: &str = include_str!("../../data/eval/medical_terms.txt");

/// Script version written into every manifest row; bump it whenever a
/// sentence text changes (ids are never reused).
pub const SCRIPT_VERSION: &str = "1";

/// Script categories (the split strata), in script order.
pub const CATEGORIES: &[&str] = &[
    "vitals",
    "medication",
    "units",
    "negation",
    "labs",
    "nursing",
    "abbreviations",
    "general",
];

const SCRIPT_HEADER: &str = "id\tcategory\ttags\tsplit\ttext\tterms\tnegations";
const CONTROLS_HEADER: &str = "id\tkind\tduration_s\tinstruction\treference";

/// One sentence of the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    /// Stable id (`med_012`).
    pub id: String,
    /// Stratum for the split (one of [`CATEGORIES`]).
    pub category: String,
    /// Content tags (`number`, `dose`, `negation`, ...).
    pub tags: Vec<String>,
    /// The split stored in the file (verified against the hash).
    pub split: Split,
    /// Verbatim reference: what the speaker reads.
    pub text: String,
    /// Style-guide terms the final text must contain (case-sensitive).
    pub terms: Vec<String>,
    /// Negation cues the final text must keep.
    pub negations: Vec<String>,
}

impl Sentence {
    /// Whether the sentence carries `tag`.
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }
}

/// Kind of a negative control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ControlKind {
    /// Silence (the speaker stays quiet).
    Silence,
    /// Ambient room / ward noise, nobody speaking to the microphone.
    RoomNoise,
    /// Coughing, throat clearing and keyboard typing, no words.
    CoughKeyboard,
    /// Ordinary non-medical Persian speech with a reference.
    NonmedicalSpeech,
}

impl ControlKind {
    /// File/manifest spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ControlKind::Silence => "silence",
            ControlKind::RoomNoise => "room_noise",
            ControlKind::CoughKeyboard => "cough_keyboard",
            ControlKind::NonmedicalSpeech => "nonmedical_speech",
        }
    }

    /// Parse the file spelling.
    pub fn parse(text: &str) -> Option<ControlKind> {
        match text {
            "silence" => Some(ControlKind::Silence),
            "room_noise" => Some(ControlKind::RoomNoise),
            "cough_keyboard" => Some(ControlKind::CoughKeyboard),
            "nonmedical_speech" => Some(ControlKind::NonmedicalSpeech),
            _ => None,
        }
    }

    /// Non-speech controls must produce no words at all.
    pub fn is_non_speech(self) -> bool {
        !matches!(self, ControlKind::NonmedicalSpeech)
    }
}

/// One negative control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    /// Stable id (`ctl_silence`).
    pub id: String,
    /// What is recorded.
    pub kind: ControlKind,
    /// Fixed length in seconds; 0 = the operator stops it.
    pub duration_s: u32,
    /// Instruction shown to the speaker.
    pub instruction: String,
    /// Reference (non-medical speech only; empty otherwise).
    pub reference: String,
}

/// The full evaluation script.
#[derive(Debug, Clone)]
pub struct Script {
    /// Sentences in file order.
    pub sentences: Vec<Sentence>,
    /// Negative controls in file order.
    pub controls: Vec<Control>,
}

fn data_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim_end_matches('\r')))
        .filter(|(_, l)| !l.trim().is_empty() && !l.starts_with('#'))
}

fn split_list(field: &str, sep: char) -> Vec<String> {
    field
        .split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Parse `script.tsv`. Errors name the line.
pub fn parse_sentences(text: &str) -> Result<Vec<Sentence>, String> {
    let mut lines = data_lines(text);
    match lines.next() {
        Some((_, header)) if header == SCRIPT_HEADER => {}
        Some((n, header)) => return Err(format!("script line {n}: bad header {header:?}")),
        None => return Err("script: empty".into()),
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (n, line) in lines {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 7 {
            return Err(format!("script line {n}: {} fields, expected 7", f.len()));
        }
        let id = f[0].trim();
        if !valid_id(id) {
            return Err(format!("script line {n}: invalid id {id:?}"));
        }
        if !seen.insert(id.to_string()) {
            return Err(format!("script line {n}: duplicate id {id}"));
        }
        let category = f[1].trim();
        if !CATEGORIES.contains(&category) {
            return Err(format!("script line {n}: unknown category {category:?}"));
        }
        let split = Split::parse(f[3]).ok_or_else(|| format!("script line {n}: bad split"))?;
        let text = f[4].trim();
        if text.is_empty() {
            return Err(format!("script line {n}: empty text"));
        }
        out.push(Sentence {
            id: id.to_string(),
            category: category.to_string(),
            tags: split_list(f[2], ','),
            split,
            text: text.to_string(),
            terms: split_list(f[5], ';'),
            negations: split_list(f[6], ';'),
        });
    }
    Ok(out)
}

/// Parse `controls.tsv`.
pub fn parse_controls(text: &str) -> Result<Vec<Control>, String> {
    let mut lines = data_lines(text);
    match lines.next() {
        Some((_, header)) if header == CONTROLS_HEADER => {}
        Some((n, header)) => return Err(format!("controls line {n}: bad header {header:?}")),
        None => return Err("controls: empty".into()),
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (n, line) in lines {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 5 {
            return Err(format!("controls line {n}: {} fields, expected 5", f.len()));
        }
        let id = f[0].trim();
        if !valid_id(id) || !seen.insert(id.to_string()) {
            return Err(format!("controls line {n}: invalid or duplicate id {id:?}"));
        }
        let kind = ControlKind::parse(f[1].trim())
            .ok_or_else(|| format!("controls line {n}: unknown kind {:?}", f[1]))?;
        let duration_s: u32 = f[2]
            .trim()
            .parse()
            .map_err(|_| format!("controls line {n}: bad duration"))?;
        let reference = f[4].trim().to_string();
        if kind.is_non_speech() != reference.is_empty() {
            return Err(format!(
                "controls line {n}: only nonmedical_speech has a reference"
            ));
        }
        if kind.is_non_speech() && duration_s == 0 {
            return Err(format!(
                "controls line {n}: non-speech control needs a duration"
            ));
        }
        out.push(Control {
            id: id.to_string(),
            kind,
            duration_s,
            instruction: f[3].trim().to_string(),
            reference,
        });
    }
    Ok(out)
}

impl Script {
    /// The embedded script, controls and their consistency checks.
    pub fn embedded() -> Result<Script, String> {
        Script::parse(SCRIPT_TSV, CONTROLS_TSV)
    }

    /// Parse and validate script + controls text.
    pub fn parse(script_tsv: &str, controls_tsv: &str) -> Result<Script, String> {
        let sentences = parse_sentences(script_tsv)?;
        let controls = parse_controls(controls_tsv)?;
        for c in &controls {
            if sentences.iter().any(|s| s.id == c.id) {
                return Err(format!("control id {} collides with a sentence id", c.id));
            }
        }
        Ok(Script {
            sentences,
            controls,
        })
    }

    /// Sentence by id.
    pub fn sentence(&self, id: &str) -> Option<&Sentence> {
        self.sentences.iter().find(|s| s.id == id)
    }

    /// Control by id.
    pub fn control(&self, id: &str) -> Option<&Control> {
        self.controls.iter().find(|c| c.id == id)
    }

    /// Ids whose stored split differs from the hash assignment (must be
    /// empty; `tests/eval_split.rs` enforces it).
    pub fn split_drift(&self) -> Vec<String> {
        let computed = assign_sentence_splits(
            self.sentences
                .iter()
                .map(|s| (s.id.as_str(), s.category.as_str())),
        );
        self.sentences
            .iter()
            .filter(|s| computed.get(&s.id) != Some(&s.split))
            .map(|s| s.id.clone())
            .collect()
    }

    /// Sentences of one split, in file order.
    pub fn sentences_in(&self, split: Split) -> impl Iterator<Item = &Sentence> {
        self.sentences.iter().filter(move |s| s.split == split)
    }
}

/// Parse the lexicon file into its terms (comments and blanks dropped,
/// duplicates removed).
pub fn parse_lexicon(text: &str) -> Vec<String> {
    let mut set = BTreeSet::new();
    for (_, line) in data_lines(text) {
        let term = line.trim();
        if !term.is_empty() {
            set.insert(term.to_string());
        }
    }
    set.into_iter().collect()
}
