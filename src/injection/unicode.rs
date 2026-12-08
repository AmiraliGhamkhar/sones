//! UTF-16 Unicode event planning for `KEYEVENTF_UNICODE` injection.
//!
//! `SendInput` in Unicode mode consumes one `WORD` (UTF-16 code unit) per
//! event pair. Characters outside the BMP therefore need two pairs (one per
//! surrogate half); both halves carry the byte range of the source `char`,
//! so a partially delivered plan can always be sliced back into text at a
//! `char` boundary ([`delivered_prefix_bytes`]).

use std::ops::Range;

/// One planned key event: one UTF-16 code unit in one direction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnicodeEvent {
    /// The UTF-16 code unit (surrogate halves stay as-is).
    pub unit: u16,
    /// `true` for the key-up half of the pair.
    pub key_up: bool,
    /// Byte range of the source text `char` that produced this unit.
    pub source: Range<usize>,
}

/// Plan the `SendInput` event stream for `text`.
///
/// Each `char` becomes 2 × (UTF-16 units) events: down+up per unit, units in
/// order. Empty text produces an empty plan.
pub fn plan_unicode(text: &str) -> Vec<UnicodeEvent> {
    let mut events = Vec::new();
    for (range, ch) in text.char_indices() {
        let source = range..range + ch.len_utf8();
        let mut buf = [0u16; 2];
        let units = ch.encode_utf16(&mut buf).to_vec();
        for unit in units {
            events.push(UnicodeEvent {
                unit,
                key_up: false,
                source: source.clone(),
            });
            events.push(UnicodeEvent {
                unit,
                key_up: true,
                source: source.clone(),
            });
        }
    }
    events
}

/// Total number of UTF-16 code units in a plan (2 events per unit).
pub fn planned_units(events: &[UnicodeEvent]) -> usize {
    events.iter().filter(|e| !e.key_up).count()
}

/// How many bytes of `text` were fully delivered given `delivered_units`
/// complete UTF-16 units from the head of the plan.
///
/// Delivery is `char`-atomic: if a split would fall inside a surrogate
/// pair (or any multi-unit `char`), the boundary moves to the start of that
/// `char`, so `&text[b..]` is always a valid, undamaged remainder.
pub fn delivered_prefix_bytes(
    events: &[UnicodeEvent],
    delivered_units: usize,
    text: &str,
) -> usize {
    let mut boundary = 0usize;
    let down: Vec<&UnicodeEvent> = events.iter().filter(|e| !e.key_up).collect();
    for (i, event) in down.iter().enumerate() {
        if i == delivered_units {
            break;
        }
        let char_complete = down
            .get(i + 1)
            .is_none_or(|next| next.source != event.source);
        boundary = if char_complete {
            event.source.end
        } else {
            event.source.start
        };
    }
    boundary.min(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_plans_nothing() {
        assert!(plan_unicode("").is_empty());
        assert_eq!(planned_units(&[]), 0);
    }

    #[test]
    fn ascii_is_one_pair_per_char() {
        let events = plan_unicode("ab");
        assert_eq!(events.len(), 4);
        assert_eq!(events[0].unit, events[1].unit);
        assert!(events[0].unit == u16::from(b'a') && !events[0].key_up);
        assert!(events[1].key_up);
        assert_eq!(events[0].source, 0..1);
        assert_eq!(events[2].source, 1..2);
    }
}
