//! Dev/test split determinism and integrity (Step 4).

use std::collections::BTreeMap;

use sones::eval::manifest::{
    MANIFEST_HEADER, ManifestRow, check_rows, parse_csv_line, parse_manifest,
};
use sones::eval::record::{Only, plan, relative_wav_path};
use sones::eval::script::{CATEGORIES, Script};
use sones::eval::split::{Split, assign_sentence_splits, fnv1a64, speaker_split};

fn script() -> Script {
    Script::embedded().expect("embedded script parses")
}

#[test]
fn stored_split_column_matches_the_hash() {
    let s = script();
    assert!(
        s.split_drift().is_empty(),
        "data/eval/script.tsv split column drifted from sones::eval::split: {:?}",
        s.split_drift()
    );
}

#[test]
fn split_is_independent_of_input_order() {
    let s = script();
    let forward: Vec<(&str, &str)> = s
        .sentences
        .iter()
        .map(|x| (x.id.as_str(), x.category.as_str()))
        .collect();
    let mut backward = forward.clone();
    backward.reverse();
    // Interleave as well: a different, deterministic permutation.
    let mut shuffled = forward.clone();
    shuffled.sort_by_key(|(id, _)| fnv1a64(id.as_bytes()));
    let a = assign_sentence_splits(forward);
    assert_eq!(a, assign_sentence_splits(backward));
    assert_eq!(a, assign_sentence_splits(shuffled));
}

#[test]
fn split_is_pinned() {
    // Golden fingerprint of the whole assignment: catches any change of
    // salt, hash or dealing rule on any platform. Never update this after
    // recordings exist.
    let s = script();
    let joined: String = s
        .sentences
        .iter()
        .map(|x| format!("{}={};", x.id, x.split))
        .collect();
    assert_eq!(format!("{:016x}", fnv1a64(joined.as_bytes())), GOLDEN_SPLIT);
    let speakers: Vec<&str> = (1..=8)
        .map(|n| speaker_split(&format!("S{n:02}")).unwrap().as_str())
        .collect();
    assert_eq!(speakers, GOLDEN_SPEAKERS);
}

const GOLDEN_SPLIT: &str = "5c4ac25e79277f7f";
const GOLDEN_SPEAKERS: [&str; 8] = ["dev", "test", "dev", "test", "test", "dev", "dev", "test"];

#[test]
fn split_is_stratified_and_balanced() {
    let s = script();
    let mut per: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for x in &s.sentences {
        let e = per.entry(x.category.as_str()).or_default();
        match x.split {
            Split::Dev => e.0 += 1,
            Split::Test => e.1 += 1,
        }
    }
    for cat in CATEGORIES {
        let (d, t) = per.get(cat).copied().unwrap_or_default();
        assert!(d + t >= 10, "category {cat} has only {} sentences", d + t);
        assert!(d.abs_diff(t) <= 1, "category {cat}: dev {d} vs test {t}");
    }
    let dev = s.sentences_in(Split::Dev).count();
    let test = s.sentences_in(Split::Test).count();
    assert!(
        (190..=220).contains(&(dev + test)),
        "{} sentences",
        dev + test
    );
    assert!(
        dev.abs_diff(test) <= CATEGORIES.len(),
        "dev {dev} test {test}"
    );
}

#[test]
fn speakers_split_in_balanced_pairs() {
    let mut dev = 0;
    for n in 1..=20 {
        if speaker_split(&format!("S{n:02}")) == Some(Split::Dev) {
            dev += 1;
        }
    }
    assert_eq!(dev, 10);
    assert_eq!(speaker_split("Ali"), None);
    assert_eq!(speaker_split("S01"), speaker_split("S01"));
}

#[test]
fn a_speaker_only_reads_their_own_split() {
    let s = script();
    for n in 1..=4 {
        let speaker = format!("S{n:02}");
        let (split, items) = plan(&s, &speaker, Only::All).unwrap();
        assert_eq!(Some(split), speaker_split(&speaker));
        let sentences: Vec<_> = items.iter().filter(|i| i.kind == "sentence").collect();
        assert_eq!(sentences.len(), s.sentences_in(split).count());
        for item in sentences {
            assert_eq!(s.sentence(&item.item_id).unwrap().split, split);
        }
        // All four controls, silence first, non-medical speech last.
        assert_eq!(items.first().unwrap().kind, "silence");
        assert_eq!(items.last().unwrap().kind, "nonmedical_speech");
        assert_eq!(
            items.len(),
            s.sentences_in(split).count() + s.controls.len()
        );
        // The order is per-speaker but reproducible.
        assert_eq!(items, plan(&s, &speaker, Only::All).unwrap().1);
    }
}

fn row(speaker: &str, item: &str, kind: &str, split: Split) -> ManifestRow {
    ManifestRow {
        speaker: speaker.into(),
        role: "nurse".into(),
        device: "headset".into(),
        room: "quiet".into(),
        item_id: item.into(),
        kind: kind.into(),
        split,
        file: relative_wav_path(speaker, "quiet", "headset", item),
        duration_ms: 1000,
        sample_rate: 16_000,
        recorded_unix: 1_800_000_000,
        script_version: "1".into(),
    }
}

fn speaker_in(split: Split) -> String {
    (1..=20)
        .map(|n| format!("S{n:02}"))
        .find(|s| speaker_split(s) == Some(split))
        .unwrap()
}

#[test]
fn manifest_check_keeps_each_speaker_in_one_split() {
    let s = script();
    let dev_speaker = speaker_in(Split::Dev);
    let dev_sentence = s.sentences_in(Split::Dev).next().unwrap().id.clone();
    let test_sentence = s.sentences_in(Split::Test).next().unwrap().id.clone();

    let good = vec![
        row(&dev_speaker, &dev_sentence, "sentence", Split::Dev),
        row(&dev_speaker, "ctl_silence", "silence", Split::Dev),
    ];
    assert!(
        check_rows(&good, &s).is_empty(),
        "{:?}",
        check_rows(&good, &s)
    );

    // A dev speaker labelled test: rejected.
    let wrong_split = vec![row(&dev_speaker, &dev_sentence, "sentence", Split::Test)];
    assert!(!check_rows(&wrong_split, &s).is_empty());
    // A dev speaker reading a test sentence: rejected.
    let wrong_sentence = vec![row(&dev_speaker, &test_sentence, "sentence", Split::Dev)];
    assert!(!check_rows(&wrong_sentence, &s).is_empty());
    // A name instead of a pseudonym: rejected.
    let named = vec![row("Ali", &dev_sentence, "sentence", Split::Dev)];
    assert!(!check_rows(&named, &s).is_empty());
    // Duplicates and escaping paths: rejected.
    let mut dup = good.clone();
    dup.push(good[0].clone());
    assert!(!check_rows(&dup, &s).is_empty());
    let mut escape = good[0].clone();
    escape.file = "../outside.wav".into();
    assert!(!check_rows(&[escape], &s).is_empty());
}

#[test]
fn manifest_round_trips_through_csv() {
    let mut r = row("S01", "vit_001", "sentence", Split::Dev);
    r.device = "usb-mic".into();
    let text = format!("{MANIFEST_HEADER}\n{}\n", r.to_csv());
    assert_eq!(parse_manifest(&text).unwrap(), vec![r.clone()]);
    // CRLF and a UTF-8 BOM (Excel) are accepted.
    let crlf = format!("\u{FEFF}{MANIFEST_HEADER}\r\n{}\r\n", r.to_csv());
    assert_eq!(parse_manifest(&crlf).unwrap(), vec![r]);
    assert_eq!(
        parse_csv_line("a,\"b,c\",\"d\"\"e\"").unwrap(),
        vec!["a", "b,c", "d\"e"]
    );
    assert!(parse_manifest("wrong,header\n").is_err());
}
