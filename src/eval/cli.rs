//! Command line of `sones eval ...` (parsed by hand: no CLI dependency).

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::manifest::{check_files, check_rows, read_manifest};
use super::record::{Only, RecordOptions, default_out_dir, sheet_html};
use super::report::Gate;
use super::runner::{RunOptions, run};
use super::script::{CATEGORIES, Script};
use super::split::{Split, speaker_split};

/// Usage text.
pub const USAGE: &str = "\
sones eval — real-speech evaluation (offline; reports carry ids and numbers only)

USAGE:
    sones eval record --speaker S01 --role nurse --device headset --room quiet
                      [--out DIR] [--audio-device NAME] [--only sentences|controls]
                      [--allow-inside-repo]
    sones eval sheet  --speaker S01 [--out FILE.html]
    sones eval check  --manifest DIR\\manifest.csv
    sones eval run    --manifest DIR\\manifest.csv --split dev|test
                      [--out DIR] [--config FILE] [--release VERSION] [--allow-repeat]
    sones eval splits

record   One prompt at a time, 16 kHz mono WAV, saved outside the repository
         (default %USERPROFILE%\\sones-eval). Speakers are pseudonyms S01, S02, …
         Roles: physician | resident | nurse | other. Resumable.
sheet    Printable right-to-left prompt sheet for a speaker, in recording order.
check    Validate a manifest: speaker/split integrity and every WAV file.
run      ASR + text pipeline over one split; writes eval-<split>-<time>.md/.json
         (default: reports\\ next to the manifest). The test split needs
         --release and is reported once per release. Exit code 3 when a
         negative control hallucinated.
splits   Which split each speaker code belongs to, and sentence counts.
";

fn parse_flags(args: &[String]) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    const SWITCHES: &[&str] = &["--allow-inside-repo", "--allow-repeat"];
    let mut values = BTreeMap::new();
    let mut switches = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if !a.starts_with("--") {
            return Err(format!("unexpected argument {a:?}"));
        }
        if SWITCHES.contains(&a.as_str()) {
            switches.push(a.clone());
            i += 1;
            continue;
        }
        let v = args
            .get(i + 1)
            .ok_or_else(|| format!("{a} needs a value"))?;
        if values.insert(a.clone(), v.clone()).is_some() {
            return Err(format!("{a} given twice"));
        }
        i += 2;
    }
    Ok((values, switches))
}

fn need<'a>(v: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {key}"))
}

fn allow_only(v: &BTreeMap<String, String>, allowed: &[&str]) -> Result<(), String> {
    for k in v.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("unknown option {k}"));
        }
    }
    Ok(())
}

fn load_config(path: Option<&str>) -> Result<crate::config::Config, String> {
    crate::config::Config::load(path.map(std::path::Path::new)).map_err(|e| e.to_string())
}

/// Entry point: `args` are the words after `sones eval`. Returns the
/// process exit code (0 ok, 1 error, 2 usage, 3 hallucination gate failed).
pub fn main(args: &[String]) -> u8 {
    let Some(cmd) = args.first() else {
        eprint!("{USAGE}");
        return 2;
    };
    let rest = &args[1..];
    let result = match cmd.as_str() {
        "record" => cmd_record(rest),
        "sheet" => cmd_sheet(rest),
        "check" => cmd_check(rest),
        "run" => cmd_run(rest),
        "splits" => cmd_splits(),
        "--help" | "-h" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => Err(format!("unknown eval command {other:?}\n\n{USAGE}")),
    };
    match result {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("error: {msg}");
            if msg.starts_with("missing")
                || msg.starts_with("unknown option")
                || msg.starts_with("unexpected")
            {
                2
            } else {
                1
            }
        }
    }
}

fn cmd_record(args: &[String]) -> Result<u8, String> {
    let (v, switches) = parse_flags(args)?;
    allow_only(
        &v,
        &[
            "--speaker",
            "--role",
            "--device",
            "--room",
            "--out",
            "--audio-device",
            "--only",
            "--config",
        ],
    )?;
    let only = match v.get("--only").map(String::as_str) {
        None | Some("all") => Only::All,
        Some("sentences") => Only::Sentences,
        Some("controls") => Only::Controls,
        Some(other) => return Err(format!("--only: unknown value {other:?}")),
    };
    let opts = RecordOptions {
        speaker: need(&v, "--speaker")?.to_string(),
        role: need(&v, "--role")?.to_string(),
        device: need(&v, "--device")?.to_string(),
        room: need(&v, "--room")?.to_string(),
        out_dir: v
            .get("--out")
            .map(PathBuf::from)
            .unwrap_or_else(default_out_dir),
        audio_device: v.get("--audio-device").cloned(),
        only,
        allow_inside_repo: switches.iter().any(|s| s == "--allow-inside-repo"),
    };
    super::record::validate_options(&opts)?;
    let config = load_config(v.get("--config").map(String::as_str))?;
    super::record::run(&opts, &config)?;
    Ok(0)
}

fn cmd_sheet(args: &[String]) -> Result<u8, String> {
    let (v, _) = parse_flags(args)?;
    allow_only(&v, &["--speaker", "--out"])?;
    let speaker = need(&v, "--speaker")?;
    let script = Script::embedded()?;
    let html = sheet_html(&script, speaker)?;
    match v.get("--out") {
        Some(path) => {
            std::fs::write(path, html).map_err(|e| format!("cannot write {path}: {e}"))?;
            println!("wrote {path}");
        }
        None => print!("{html}"),
    }
    Ok(0)
}

fn cmd_check(args: &[String]) -> Result<u8, String> {
    let (v, _) = parse_flags(args)?;
    allow_only(&v, &["--manifest"])?;
    let path = PathBuf::from(need(&v, "--manifest")?);
    let script = Script::embedded()?;
    let rows = read_manifest(&path)?;
    let dir = path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut problems = check_rows(&rows, &script);
    problems.extend(check_files(&rows, &dir));
    let mut speakers: BTreeMap<Split, std::collections::BTreeSet<&str>> = BTreeMap::new();
    for r in &rows {
        speakers.entry(r.split).or_default().insert(&r.speaker);
    }
    for split in [Split::Dev, Split::Test] {
        let n = rows.iter().filter(|r| r.split == split).count();
        let sp = speakers
            .get(&split)
            .map(|s| s.iter().copied().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        println!("{split}: {n} recordings, speakers: {sp}");
    }
    if problems.is_empty() {
        println!("manifest OK ({} rows)", rows.len());
        Ok(0)
    } else {
        for p in &problems {
            println!("problem: {p}");
        }
        Err(format!("{} problems", problems.len()))
    }
}

fn cmd_run(args: &[String]) -> Result<u8, String> {
    let (v, switches) = parse_flags(args)?;
    allow_only(
        &v,
        &["--manifest", "--split", "--out", "--config", "--release"],
    )?;
    let split = Split::parse(need(&v, "--split")?).ok_or("--split must be dev or test")?;
    let config = load_config(v.get("--config").map(String::as_str))?;
    crate::diagnostics::init_from_name("warn");
    let opts = RunOptions {
        manifest: PathBuf::from(need(&v, "--manifest")?),
        split,
        out_dir: v.get("--out").map(PathBuf::from),
        release: v.get("--release").cloned(),
        allow_repeat: switches.iter().any(|s| s == "--allow-repeat"),
    };
    let outcome = run(&config, &opts)?;
    println!("{}", outcome.summary);
    println!("report: {}", outcome.markdown.display());
    println!("json:   {}", outcome.json.display());
    Ok(if outcome.gate == Gate::Fail { 3 } else { 0 })
}

fn cmd_splits() -> Result<u8, String> {
    let script = Script::embedded()?;
    println!("Speaker codes (pairs share a role; one of each pair is dev, the other test):");
    for pair in 1..=10u32 {
        let a = format!("S{:02}", 2 * pair - 1);
        let b = format!("S{:02}", 2 * pair);
        println!(
            "  {a} {:<4}  {b} {}",
            speaker_split(&a).map(Split::as_str).unwrap_or("?"),
            speaker_split(&b).map(Split::as_str).unwrap_or("?")
        );
    }
    println!("\nSentences per category (dev / test):");
    for cat in CATEGORIES {
        let dev = script
            .sentences
            .iter()
            .filter(|s| s.category == *cat && s.split == Split::Dev)
            .count();
        let test = script
            .sentences
            .iter()
            .filter(|s| s.category == *cat && s.split == Split::Test)
            .count();
        println!("  {cat:<14} {dev:>3} / {test}");
    }
    println!(
        "  {:<14} {:>3} / {}",
        "total",
        script.sentences_in(Split::Dev).count(),
        script.sentences_in(Split::Test).count()
    );
    println!("\nControls per speaker session: {}", script.controls.len());
    Ok(0)
}
