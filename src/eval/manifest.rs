//! The recording manifest: one CSV row per recorded file, written by
//! `sones eval record` next to the recordings (never in the repository).
//!
//! Columns: `speaker,role,device,room,item_id,kind,split,file,duration_ms,
//! sample_rate,recorded_unix,script_version`. `file` is relative to the
//! manifest's folder, so the whole folder can be moved (e.g. onto an
//! encrypted drive). Speaker codes are pseudonyms (`S01`); names never
//! appear anywhere in the evaluation data.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::script::Script;
use super::split::{Split, speaker_split};

/// Header line of every manifest.
pub const MANIFEST_HEADER: &str = "speaker,role,device,room,item_id,kind,split,file,duration_ms,sample_rate,recorded_unix,script_version";

/// Allowed speaker roles (categories only).
pub const ROLES: &[&str] = &["physician", "resident", "nurse", "other"];

/// Kind column value for a script sentence.
pub const KIND_SENTENCE: &str = "sentence";

/// One manifest row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestRow {
    /// Speaker pseudonym (`S03`).
    pub speaker: String,
    /// Role category (`nurse`).
    pub role: String,
    /// Microphone label (`headset`, `laptop`).
    pub device: String,
    /// Room label (`quiet`, `ward`).
    pub room: String,
    /// Script sentence id or control id.
    pub item_id: String,
    /// `sentence` or a control kind (`silence`, ...).
    pub kind: String,
    /// Split of the speaker.
    pub split: Split,
    /// WAV path relative to the manifest folder (forward slashes).
    pub file: String,
    /// Recording length in milliseconds.
    pub duration_ms: u64,
    /// WAV sample rate.
    pub sample_rate: u32,
    /// Recording time (Unix seconds, UTC).
    pub recorded_unix: u64,
    /// Script version the speaker read.
    pub script_version: String,
}

impl ManifestRow {
    /// Sample id used in reports: file stem
    /// (`S03_ward_headset_med_012`).
    pub fn sample_id(&self) -> String {
        format!(
            "{}_{}_{}_{}",
            self.speaker, self.room, self.device, self.item_id
        )
    }

    /// The row as one CSV line (no newline).
    pub fn to_csv(&self) -> String {
        [
            self.speaker.clone(),
            self.role.clone(),
            self.device.clone(),
            self.room.clone(),
            self.item_id.clone(),
            self.kind.clone(),
            self.split.as_str().to_string(),
            self.file.clone(),
            self.duration_ms.to_string(),
            self.sample_rate.to_string(),
            self.recorded_unix.to_string(),
            self.script_version.clone(),
        ]
        .iter()
        .map(|f| csv_field(f))
        .collect::<Vec<_>>()
        .join(",")
    }

    /// Absolute path of the WAV file given the manifest's folder.
    pub fn wav_path(&self, manifest_dir: &Path) -> PathBuf {
        let mut p = manifest_dir.to_path_buf();
        for part in self.file.split('/') {
            p.push(part);
        }
        p
    }
}

/// Labels (device, room) are short and machine-safe so they can go into
/// file names: `[a-z0-9-]`, 1–24 characters.
pub fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 24
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Split one CSV line into fields (RFC 4180 quoting, single line).
pub fn parse_csv_line(line: &str) -> Result<Vec<String>, String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == ',' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if in_quotes {
        return Err("unterminated quote".into());
    }
    fields.push(cur);
    Ok(fields)
}

/// Parse a whole manifest (header required).
pub fn parse_manifest(text: &str) -> Result<Vec<ManifestRow>, String> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut lines = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    match lines.next() {
        Some((_, h)) if h == MANIFEST_HEADER => {}
        _ => return Err(format!("manifest: first line must be {MANIFEST_HEADER:?}")),
    }
    let mut rows = Vec::new();
    for (i, line) in lines {
        let n = i + 1;
        let f = parse_csv_line(line).map_err(|e| format!("manifest line {n}: {e}"))?;
        if f.len() != 12 {
            return Err(format!(
                "manifest line {n}: {} fields, expected 12",
                f.len()
            ));
        }
        let num = |k: usize, what: &str| -> Result<u64, String> {
            f[k].trim()
                .parse::<u64>()
                .map_err(|_| format!("manifest line {n}: bad {what}"))
        };
        rows.push(ManifestRow {
            speaker: f[0].trim().to_string(),
            role: f[1].trim().to_string(),
            device: f[2].trim().to_string(),
            room: f[3].trim().to_string(),
            item_id: f[4].trim().to_string(),
            kind: f[5].trim().to_string(),
            split: Split::parse(&f[6]).ok_or_else(|| format!("manifest line {n}: bad split"))?,
            file: f[7].trim().to_string(),
            duration_ms: num(8, "duration_ms")?,
            sample_rate: num(9, "sample_rate")? as u32,
            recorded_unix: num(10, "recorded_unix")?,
            script_version: f[11].trim().to_string(),
        });
    }
    Ok(rows)
}

/// Read and parse a manifest file.
pub fn read_manifest(path: &Path) -> Result<Vec<ManifestRow>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read manifest {}: {e}", path.display()))?;
    parse_manifest(&text)
}

/// Append rows to a manifest, writing the header first when the file is
/// new or empty.
pub fn append_rows(path: &Path, rows: &[ManifestRow]) -> std::io::Result<()> {
    use std::io::Write;
    let needs_header = std::fs::metadata(path)
        .map(|m| m.len() == 0)
        .unwrap_or(true);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if needs_header {
        writeln!(file, "{MANIFEST_HEADER}")?;
    }
    for row in rows {
        writeln!(file, "{}", row.to_csv())?;
    }
    file.flush()
}

/// Integrity problems of a manifest against the script. Empty = valid.
///
/// Checked: pseudonym format, role/labels, every row's split equals its
/// speaker's split (so a speaker can never be in both), sentence rows only
/// use sentences of that split, ids and kinds exist, no duplicate
/// (speaker, room, device, item), safe relative file paths.
pub fn check_rows(rows: &[ManifestRow], script: &Script) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    let mut speaker_splits: BTreeMap<&str, BTreeSet<Split>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        let at = format!("row {} ({})", i + 1, r.sample_id());
        let Some(expected) = speaker_split(&r.speaker) else {
            problems.push(format!("{at}: speaker must be a pseudonym like S01"));
            continue;
        };
        speaker_splits
            .entry(&r.speaker)
            .or_default()
            .insert(r.split);
        if r.split != expected {
            problems.push(format!(
                "{at}: speaker {} belongs to {expected}, row says {}",
                r.speaker, r.split
            ));
        }
        if !ROLES.contains(&r.role.as_str()) {
            problems.push(format!("{at}: role must be one of {ROLES:?}"));
        }
        if !valid_label(&r.device) || !valid_label(&r.room) {
            problems.push(format!("{at}: device/room labels must be [a-z0-9-]"));
        }
        if r.kind == KIND_SENTENCE {
            match script.sentence(&r.item_id) {
                None => problems.push(format!("{at}: unknown sentence id")),
                Some(s) if s.split != expected => problems.push(format!(
                    "{at}: sentence {} is in {}, speaker {} reads only {expected}",
                    s.id, s.split, r.speaker
                )),
                Some(_) => {}
            }
        } else {
            match script.control(&r.item_id) {
                None => problems.push(format!("{at}: unknown control id")),
                Some(c) if c.kind.as_str() != r.kind => {
                    problems.push(format!("{at}: kind {} does not match control", r.kind))
                }
                Some(_) => {}
            }
        }
        if r.file.is_empty()
            || r.file.starts_with('/')
            || r.file.contains('\\')
            || r.file.contains(':')
            || r.file.split('/').any(|p| p == "..")
        {
            problems.push(format!(
                "{at}: file must be a relative path inside the manifest folder"
            ));
        }
        if !seen.insert((
            r.speaker.clone(),
            r.room.clone(),
            r.device.clone(),
            r.item_id.clone(),
        )) {
            problems.push(format!("{at}: duplicate recording of the same item"));
        }
    }
    for (speaker, splits) in speaker_splits {
        if splits.len() > 1 {
            problems.push(format!("speaker {speaker} appears in both dev and test"));
        }
    }
    problems
}

/// [`check_rows`] plus file checks: every WAV exists and is 16 kHz mono.
pub fn check_files(rows: &[ManifestRow], manifest_dir: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for r in rows {
        let path = r.wav_path(manifest_dir);
        match crate::audio::wav::read_wav_info(&path) {
            Ok(info) => {
                if info.sample_rate != 16_000 || info.channels != 1 {
                    problems.push(format!(
                        "{}: {} Hz, {} ch (expected 16000 Hz mono)",
                        r.sample_id(),
                        info.sample_rate,
                        info.channels
                    ));
                }
            }
            Err(_) => problems.push(format!("{}: missing or unreadable WAV", r.sample_id())),
        }
    }
    problems
}
