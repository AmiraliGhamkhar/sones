//! Deterministic dev/test split.
//!
//! Two rules keep the test set honest:
//!
//! 1. **Sentences**: within each script category the sentence ids are
//!    ordered by a stable 64-bit FNV-1a hash and dealt alternately to dev
//!    and test (which split gets the first one is itself hashed from the
//!    category), so each category is split ~50/50 and the assignment never
//!    depends on file order, platform or Rust version.
//! 2. **Speakers**: a speaker belongs to exactly one split. Speaker codes
//!    are `S01`, `S02`, ...; consecutive codes form a pair (`S01`+`S02`,
//!    `S03`+`S04`, ...) and a hash of the pair decides which member is dev
//!    and which is test. Any even number of speakers is therefore split
//!    exactly in half, and giving both codes of a pair the same role
//!    (two physicians, two nurses) balances roles across the splits.
//!
//! A speaker only reads the sentences of their own split, so a test
//! recording never shares a voice *or* a sentence with the dev set.

use std::collections::BTreeMap;

/// Salt of every split hash. Changing it re-deals the whole split: never
/// change it after recordings exist.
pub const SPLIT_SALT: &str = "sones-eval-v1";

/// One side of the split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Split {
    /// Development set: the only data allowed for tuning (rules, settings).
    Dev,
    /// Held-out test set: reported once per release, never tuned on.
    Test,
}

impl Split {
    /// `"dev"` or `"test"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Split::Dev => "dev",
            Split::Test => "test",
        }
    }

    /// Parse `"dev"` / `"test"` (case-insensitive).
    pub fn parse(text: &str) -> Option<Split> {
        match text.trim().to_ascii_lowercase().as_str() {
            "dev" => Some(Split::Dev),
            "test" => Some(Split::Test),
            _ => None,
        }
    }

    /// The other split.
    pub fn other(self) -> Split {
        match self {
            Split::Dev => Split::Test,
            Split::Test => Split::Dev,
        }
    }
}

impl std::fmt::Display for Split {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 64-bit FNV-1a over `bytes` (stable across platforms and versions).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn salted(kind: &str, key: &str) -> u64 {
    fnv1a64(format!("{SPLIT_SALT}|{kind}|{key}").as_bytes())
}

/// SplitMix64 finalizer: FNV-1a alone mixes its high bits poorly for keys
/// that differ only in the last character, so single-bit decisions use
/// the mixed value.
pub fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn coin(kind: &str, key: &str) -> bool {
    mix64(salted(kind, key)) >> 63 == 0
}

/// Parse a speaker pseudonym `S` + two or three digits (`S01`, `S112`) to
/// its number. Anything else (in particular a real name) is rejected.
pub fn speaker_number(speaker: &str) -> Option<u32> {
    let digits = speaker.strip_prefix('S')?;
    if !(2..=3).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    (n > 0).then_some(n)
}

/// The split a speaker belongs to, or `None` for an invalid pseudonym.
pub fn speaker_split(speaker: &str) -> Option<Split> {
    let n = speaker_number(speaker)?;
    let pair = n.div_ceil(2);
    let first_is_dev = coin("speaker-pair", &pair.to_string());
    let first = if first_is_dev {
        Split::Dev
    } else {
        Split::Test
    };
    Some(if n % 2 == 1 { first } else { first.other() })
}

/// Deal sentences to dev/test, stratified by category. Input: `(id,
/// category)` pairs; ids must be unique. Output is keyed by id.
pub fn assign_sentence_splits<'a, I>(items: I) -> BTreeMap<String, Split>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut by_category: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (id, category) in items {
        by_category.entry(category).or_default().push(id);
    }
    let mut out = BTreeMap::new();
    for (category, mut ids) in by_category {
        ids.sort_by(|a, b| {
            salted("sentence", a)
                .cmp(&salted("sentence", b))
                .then_with(|| a.cmp(b))
        });
        let first = if coin("category", category) {
            Split::Dev
        } else {
            Split::Test
        };
        for (k, id) in ids.into_iter().enumerate() {
            let split = if k % 2 == 0 { first } else { first.other() };
            out.insert(id.to_string(), split);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_matches_reference_vectors() {
        // Published FNV-1a 64 test vectors.
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x85944171f73967e8);
    }

    #[test]
    fn speaker_pairs_split_in_half() {
        for pair in 1..=50u32 {
            let a = speaker_split(&format!("S{:02}", 2 * pair - 1)).unwrap();
            let b = speaker_split(&format!("S{:02}", 2 * pair)).unwrap();
            assert_ne!(a, b, "pair {pair}");
        }
    }

    #[test]
    fn speaker_pseudonyms_are_strict() {
        assert_eq!(speaker_number("S01"), Some(1));
        assert_eq!(speaker_number("S120"), Some(120));
        for bad in [
            "", "S", "S0", "S3", "S00", "s01", "S01a", "Ali", "S1234", "01",
        ] {
            assert_eq!(speaker_number(bad), None, "{bad}");
        }
    }
}
