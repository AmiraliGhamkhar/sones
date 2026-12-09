//! Persian-English BiDi handling.
//!
//! Ported from the reference implementation
//! (<https://github.com/AmiraliGhamkhar/deepgram-fa-speech> @ `95c36d6c`,
//! `medical_stt/processing/bidi.py`). Three representations of the same
//! utterance are kept explicitly distinct:
//!
//! * **logical** — the transcript exactly as recognized/normalized, in
//!   logical (reading/typing) order. The only representation stored, logged
//!   or used for terminology processing. Never reordered here.
//! * **display** — a visual-order string for renderers that do not
//!   implement the Unicode Bidirectional Algorithm themselves. The
//!   reference delegates to `python-bidi`; this port ships a **simplified
//!   deterministic run-reversal renderer** (no new dependencies): RTL runs
//!   are reversed per character and run order follows the base direction,
//!   while Latin words and numbers stay internally left-to-right. It is
//!   pinned by tests and is NOT a full UAX #9 implementation; it must never
//!   feed back into processing.
//! * **injected** — the logical string plus at most one leading directional
//!   mark (RLM/LRM, never RLE/PDF embeddings) for pasting into applications
//!   that run their own UBA (virtually all editors/EMR/browser fields).

const RLM: char = '\u{200f}';
const LRM: char = '\u{200e}';
const ZWNJ: char = '\u{200c}';
const ZWJ: char = '\u{200d}';

/// Strong direction of a character, approximating UBA bidi classes for the
/// scripts this product handles: Arabic-script letters (class R/AL) are
/// `rtl`, other alphabetic characters (Latin, Greek, Cyrillic, CJK — class
/// L) are `ltr`; digits, marks and punctuation are neutral (`None`).
fn strong_direction(ch: char) -> Option<&'static str> {
    if ch == '\u{061c}' {
        return Some("rtl"); // Arabic Letter Mark (bidi class AL)
    }
    if ch.is_alphabetic() {
        let code = ch as u32;
        let rtl_range = (0x0590..=0x05ff).contains(&code) // Hebrew
            || (0x0600..=0x06ff).contains(&code) // Arabic
            || (0x0750..=0x077f).contains(&code) // Arabic Supplement
            || (0x0780..=0x07ff).contains(&code) // Thaana, N'Ko
            || (0x0800..=0x085f).contains(&code) // Samaritan, Mandaic
            || (0x08a0..=0x08ff).contains(&code) // Arabic Extended-A
            || (0xfb50..=0xfdff).contains(&code) // Arabic Presentation Forms-A
            || (0xfe70..=0xfeff).contains(&code); // Arabic Presentation Forms-B
        return Some(if rtl_range { "rtl" } else { "ltr" });
    }
    None
}

/// Paragraph direction from the majority of strong characters; ties fall
/// back to the first strong character, pure-neutral text to LTR.
pub fn base_direction(text: &str) -> &'static str {
    let mut rtl_count = 0;
    let mut ltr_count = 0;
    let mut first_strong = None;
    for ch in text.chars() {
        match strong_direction(ch) {
            Some("rtl") => rtl_count += 1,
            Some("ltr") => ltr_count += 1,
            _ => continue,
        }
        if first_strong.is_none() {
            first_strong = strong_direction(ch);
        }
    }
    if rtl_count == 0 && ltr_count == 0 {
        return "ltr";
    }
    if rtl_count > ltr_count {
        return "rtl";
    }
    if ltr_count > rtl_count {
        return "ltr";
    }
    first_strong.unwrap_or("ltr")
}

/// True if `text` contains any RTL strong character.
pub fn has_rtl_content(text: &str) -> bool {
    text.chars().any(|c| strong_direction(c) == Some("rtl"))
}

/// True if `text` contains any LTR strong character.
pub fn has_ltr_content(text: &str) -> bool {
    text.chars().any(|c| strong_direction(c) == Some("ltr"))
}

/// True if both directions occur.
pub fn is_mixed_direction(text: &str) -> bool {
    has_rtl_content(text) && has_ltr_content(text)
}

/// Explicit separation of logical/display/injected representations of the
/// same utterance (reference `TranscriptView`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptView {
    /// Logical (reading/typing) order — the canonical transcript.
    pub logical: String,
    /// Visual order for UBA-naive renderers (simplified renderer).
    pub display: String,
    /// Logical plus at most one leading directional mark, for pasting into
    /// UBA-aware applications.
    pub injected: String,
}

/// Builds all three representations of `logical_text`.
pub fn build_transcript_view(logical_text: &str) -> TranscriptView {
    TranscriptView {
        logical: logical_text.to_string(),
        display: to_display(logical_text),
        injected: to_injected(logical_text),
    }
}

/// Logical-order string plus at most one leading directional mark (RLM for
/// RTL paragraphs, LRM for LTR), for target applications that run their own
/// UBA. Never RLE/PDF embeddings: those override the target's algorithm and
/// corrupt mixed strings like "فشار خون 120/80 mmHg".
pub fn to_injected(text: &str) -> String {
    if text.is_empty() {
        return text.to_string();
    }
    let mark = match base_direction(text) {
        "rtl" => RLM,
        _ => LRM,
    };
    if text.starts_with(RLM) || text.starts_with(LRM) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + mark.len_utf8());
    out.push(mark);
    out.push_str(text);
    out
}

/// Visual-order string for a UBA-naive renderer.
///
/// Simplified deterministic renderer (see module docs): the logical string
/// is segmented into atoms (RTL words incl. ZWNJ compounds, Latin words,
/// numbers, neutral runs); atoms are laid out in base-direction order
/// (reversed for RTL paragraphs), RTL atoms are reversed per character, and
/// Latin/number atoms keep their internal order so "120/80" and "mmHg" are
/// never corrupted. Character multiset is preserved exactly.
pub fn to_display(text: &str) -> String {
    if text.is_empty() {
        return text.to_string();
    }
    let atoms = segment_atoms(text);
    let base_rtl = base_direction(text) == "rtl";

    // Resolve neutral runs: same direction on both sides -> that direction,
    // otherwise the base direction.
    let mut resolved: Vec<Atom> = Vec::with_capacity(atoms.len());
    for (i, atom) in atoms.iter().enumerate() {
        if atom.dir != Dir::Neutral {
            resolved.push(atom.clone());
            continue;
        }
        let prev_dir = resolved
            .iter()
            .rev()
            .find(|a| a.dir != Dir::Neutral)
            .map(|a| a.dir);
        let next_dir = atoms[i + 1..]
            .iter()
            .find(|a| a.dir != Dir::Neutral)
            .map(|a| a.dir);
        let dir = match (prev_dir, next_dir) {
            (Some(p), Some(n)) if p == n => p,
            _ => {
                if base_rtl {
                    Dir::Rtl
                } else {
                    Dir::Ltr
                }
            }
        };
        resolved.push(Atom {
            text: atom.text.clone(),
            dir,
        });
    }

    let mut ordered: Vec<&Atom> = resolved.iter().collect();
    if base_rtl {
        ordered.reverse();
    }
    let mut out = String::with_capacity(text.len());
    for atom in ordered {
        match atom.dir {
            Dir::Rtl => out.extend(atom.text.chars().rev()),
            Dir::Ltr | Dir::Neutral => out.push_str(&atom.text),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dir {
    Rtl,
    Ltr,
    Neutral,
}

#[derive(Debug, Clone)]
struct Atom {
    text: String,
    dir: Dir,
}

/// Segments the logical string into directional atoms.
fn segment_atoms(text: &str) -> Vec<Atom> {
    let chars: Vec<char> = text.chars().collect();
    let mut atoms = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if is_digit(ch) {
            let start = i;
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                if is_digit(c) {
                    i += 1;
                } else if matches!(c, '.' | ',' | ':' | '/' | 'x' | 'X' | '×' | '-')
                    && i + 1 < chars.len()
                    && is_digit(chars[i + 1])
                {
                    i += 2;
                } else if c == '%' && i == start + (i - start) {
                    i += 1;
                    break;
                } else {
                    break;
                }
            }
            atoms.push(Atom {
                text: chars[start..i].iter().collect(),
                dir: Dir::Ltr,
            });
        } else if strong_direction(ch) == Some("rtl") {
            let start = i;
            i += 1;
            while i < chars.len()
                && (strong_direction(chars[i]) == Some("rtl")
                    || (chars[i] == ZWNJ || chars[i] == ZWJ)
                        && strong_direction(chars.get(i + 1).copied().unwrap_or(' '))
                            == Some("rtl"))
            {
                i += 1;
            }
            atoms.push(Atom {
                text: chars[start..i].iter().collect(),
                dir: Dir::Rtl,
            });
        } else if ch.is_alphabetic() {
            // Latin (non-RTL) word, digits may be embedded ("HbA1c").
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_alphabetic() && strong_direction(chars[i]) != Some("rtl")
                    || is_digit(chars[i]))
            {
                i += 1;
            }
            atoms.push(Atom {
                text: chars[start..i].iter().collect(),
                dir: Dir::Ltr,
            });
        } else {
            let start = i;
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                let neutral = !is_digit(c) && strong_direction(c).is_none() && !c.is_alphabetic();
                if !neutral {
                    break;
                }
                i += 1;
            }
            atoms.push(Atom {
                text: chars[start..i].iter().collect(),
                dir: Dir::Neutral,
            });
        }
    }
    atoms
}

fn is_digit(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(s: &str) -> String {
        s.chars().rev().collect()
    }

    #[test]
    fn majority_strong_wins_with_first_strong_tiebreak() {
        assert_eq!(base_direction("MI در ECG مشاهده شد"), "rtl");
        assert_eq!(base_direction("بیمار CT scan normal"), "ltr");
        assert_eq!(base_direction("AB حس"), "ltr");
        assert_eq!(base_direction("حس AB"), "rtl");
        assert_eq!(base_direction("123 456"), "ltr");
    }

    #[test]
    fn injected_gets_exactly_one_leading_mark() {
        let injected = to_injected("فشار خون 120/80 mmHg");
        assert!(injected.starts_with(RLM));
        assert_eq!(injected.matches(RLM).count(), 1);
        // Already-marked text is returned unchanged (idempotent).
        assert_eq!(to_injected(&injected), injected);
        assert_eq!(to_injected(""), "");
    }

    #[test]
    fn display_keeps_numbers_and_latin_intact_in_rtl_paragraph() {
        let display = to_display("فشار خون 120/80 mmHg");
        assert!(display.contains("120/80"), "{display:?}");
        assert!(display.contains("mmHg"), "{display:?}");
        // Same character multiset as logical.
        let mut a: Vec<char> = display.chars().collect();
        let mut b: Vec<char> = "فشار خون 120/80 mmHg".chars().collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn display_run_order_follows_base_direction() {
        // RTL paragraph: runs in reverse, RTL words reversed per character.
        let expected = format!("mmHg 120/80 {} {}", rev("خون"), rev("فشار"));
        assert_eq!(to_display("فشار خون 120/80 mmHg"), expected);
    }
}
