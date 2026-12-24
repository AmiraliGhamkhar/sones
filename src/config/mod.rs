//! TOML-based configuration: typed schema, defaults, loading and validation.
//!
//! Resolution order for the config file:
//! 1. `SONES_CONFIG` environment variable (explicit path),
//! 2. platform config directory (`%APPDATA%\Sones\config.toml` on Windows,
//!    `$XDG_CONFIG_HOME/sones/config.toml` on Unix),
//! 3. built-in defaults from `config/default.toml` (embedded in the binary).
//!
//! A user file is applied field-by-field over the built-in defaults: any
//! omitted key keeps its default value. Unknown keys are rejected so typos
//! surface as errors instead of silent misconfiguration.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ConfigError;

/// Built-in defaults, embedded so the binary is self-contained.
pub const DEFAULT_TOML: &str = include_str!("../../config/default.toml");

/// Top-level configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Application section.
    pub app: AppConfig,
    /// Logging section.
    pub log: LogConfig,
    /// Audio capture section.
    pub audio: AudioConfig,
    /// ASR engine section.
    pub asr: AsrConfig,
    /// Session behavior section.
    pub session: SessionConfig,
    /// Deterministic medical text processing section.
    pub processing: ProcessingConfig,
    /// Text injection section (Phase 6 focus tracking + injection).
    pub injection: InjectionConfig,
    /// UI section.
    pub ui: UiConfig,
}

/// `[app]` — general application settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppConfig {
    /// Human-readable application name.
    pub name: String,
    /// Recognition language slot ("en" or "fa" for the en-fa model).
    pub language: String,
}

/// `[log]` — logging settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogConfig {
    /// Level name: off | error | warn | info | debug | trace.
    pub level: String,
}

/// `[audio]` — capture settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioConfig {
    /// Capture device name, or "default".
    pub device: String,
    /// Capture block size in milliseconds.
    pub block_ms: u64,
    /// Bounded capture queue capacity in milliseconds (16 kHz mono).
    pub queue_capacity_ms: u64,
    /// Session stop policy for queued audio: "drain" or "discard".
    pub shutdown: crate::audio::ShutdownPolicy,
    /// Remove DC offset and high-pass the input before ASR
    /// ([`crate::audio::frontend`]).
    pub highpass: bool,
    /// High-pass corner frequency in Hz (20..=300).
    pub highpass_hz: f32,
}

/// `[asr]` — engine settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AsrConfig {
    /// Engine selector: "tinyasr" or "null".
    pub engine: String,
    /// Path to the uncompressed TinyASR model (`.tzf`).
    pub model: PathBuf,
    /// Path to the Silero VAD ONNX file.
    pub vad: PathBuf,
    /// tinypar paragraph/line-break model (`.tpar`); empty string disables
    /// it. When the file does not exist it is skipped with a warning.
    pub para: PathBuf,
    /// Also load tinypar when `injection.mode = "live"`. Off by default:
    /// live injection is append-only and never types its paragraph breaks,
    /// so the model would only cost load time, memory and a whole-session
    /// `Replaced` rewrite at Stop. `--transcribe` (file mode) and on-stop
    /// mode load it whenever `para` names a file.
    pub para_live: bool,
    /// Speed/quality preset: "quality" | "balanced" | "low_end". It sets
    /// `beam`, `threads` and `low_cpu`; each of those keys, when written
    /// explicitly, overrides the preset.
    pub profile: String,
    /// Language assumed first when several are allowed (`app.language` =
    /// "fa,en" or "auto"); ignored when it is not one of them.
    pub start_lang: String,
    /// Beam width of the full-context pass (1 = greedy); `None` = preset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beam: Option<usize>,
    /// Worker threads for the engine (1 = calling thread only); `None` =
    /// preset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<usize>,
    /// Save CPU in live sessions (TinyASR low-CPU mode); `None` = preset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_cpu: Option<bool>,
    /// Expected decode real-time factor, used by TinyASR to pace
    /// re-decodes only when no clock is available (Sones always passes a
    /// monotonic clock, so this is a fallback).
    pub decode_rtf: f32,
    /// `[asr.biasing]`: decoder-level biasing toward the medical lexicon
    /// (v0.3.0). Kept last so the TOML writer puts the sub-table after the
    /// plain keys.
    pub biasing: BiasingConfig,
}

/// `[asr.biasing]` — contextual biasing of the beam search toward the
/// medical lexicon's spoken forms ([`crate::asr::bias`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BiasingConfig {
    /// Bias the full-context beam search (beam >= 2) toward the lexicon.
    pub enabled: bool,
    /// Bonus per matched letter, nats (0 < weight <= 2).
    pub weight: f32,
    /// Extra bonus for a completed phrase, nats (0..=5).
    pub completion: f32,
    /// Cap on one phrase's letter bonus, nats (0 < max_boost <= 10).
    pub max_boost: f32,
    /// Bias only on frames whose blank probability is at most this
    /// (0.5..=1.0): biasing never adds words on silence.
    pub max_blank_prob: f32,
    /// Bias only tokens at least this probable, as a log-probability
    /// (-20..=0).
    pub min_token_logp: f32,
    /// Keep the unbiased words whenever biasing would change numbers,
    /// units, digit identifiers or negations (strongly recommended).
    pub guard: bool,
    /// Lexicon file; empty = the built-in `data/medical_lexicon.toml`.
    pub lexicon: PathBuf,
}

impl Default for BiasingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            weight: 0.8,
            completion: 1.5,
            max_boost: 6.0,
            max_blank_prob: 0.95,
            min_token_logp: -6.0,
            guard: true,
            lexicon: PathBuf::new(),
        }
    }
}

impl BiasingConfig {
    /// The engine parameters.
    pub fn params(&self) -> crate::asr::bias::BiasParams {
        crate::asr::bias::BiasParams {
            weight: self.weight,
            completion: self.completion,
            max_boost: self.max_boost,
            max_blank_prob: self.max_blank_prob,
            min_token_logp: self.min_token_logp,
            guard: self.guard,
        }
    }
}

/// Engine presets selected by `asr.profile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsrProfile {
    /// Best accuracy: beam 8, one thread per physical core, no low-CPU mode.
    Quality,
    /// Default: beam 4, 2 threads, no low-CPU mode.
    Balanced,
    /// Weak CPUs: beam 2, 1 thread, low-CPU mode.
    LowEnd,
}

/// Values a preset sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsrPreset {
    /// Beam width of the full-context pass.
    pub beam: usize,
    /// Engine worker threads.
    pub threads: usize,
    /// TinyASR low-CPU mode.
    pub low_cpu: bool,
}

impl AsrProfile {
    /// Parse `asr.profile`.
    pub fn parse(name: &str) -> Option<AsrProfile> {
        match name {
            "quality" => Some(AsrProfile::Quality),
            "balanced" => Some(AsrProfile::Balanced),
            "low_end" => Some(AsrProfile::LowEnd),
            _ => None,
        }
    }

    /// The preset values. `physical_cores` is used by `quality` only.
    pub fn preset(self, physical_cores: usize) -> AsrPreset {
        match self {
            AsrProfile::Quality => AsrPreset {
                beam: 8,
                threads: physical_cores.clamp(1, 64),
                low_cpu: false,
            },
            AsrProfile::Balanced => AsrPreset {
                beam: 4,
                threads: 2,
                low_cpu: false,
            },
            AsrProfile::LowEnd => AsrPreset {
                beam: 2,
                threads: 1,
                low_cpu: true,
            },
        }
    }
}

impl AsrConfig {
    /// The selected preset (unknown names fall back to `balanced`; they
    /// are rejected by [`Config::validate`]).
    pub fn preset(&self) -> AsrPreset {
        AsrProfile::parse(&self.profile)
            .unwrap_or(AsrProfile::Balanced)
            .preset(crate::asr::physical_cores())
    }

    /// Effective beam: the explicit key, else the preset.
    pub fn effective_beam(&self) -> usize {
        self.beam.unwrap_or_else(|| self.preset().beam)
    }

    /// Effective worker threads: the explicit key, else the preset.
    pub fn effective_threads(&self) -> usize {
        self.threads.unwrap_or_else(|| self.preset().threads)
    }

    /// Effective low-CPU mode: the explicit key, else the preset.
    pub fn effective_low_cpu(&self) -> bool {
        self.low_cpu.unwrap_or_else(|| self.preset().low_cpu)
    }
}

/// `[session]` — dictation session behavior.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    /// Endpointing reaction to end-of-utterance signals (engine `Eou` or
    /// the silence fallback): "record", "signal" or "auto-stop".
    pub eou_policy: String,
    /// For "auto-stop": minimum P(finished) that ends the dictation.
    pub eou_min_p: f32,
    /// Silence fallback in ms (used only when the model has no end-of-turn
    /// head, or `force_silence_fallback` is set).
    pub silence_fallback_ms: u64,
    /// Apply the silence fallback even when the model has an EOU head.
    pub force_silence_fallback: bool,
    /// What Stop does with queued-but-unprocessed audio: "drain" or
    /// "discard" (counted in the shutdown report).
    pub shutdown: crate::audio::ShutdownPolicy,
    /// Bounded transcript buffer: committed words beyond this limit drop
    /// the oldest (flagged in session status).
    pub transcript_max_words: usize,
}

/// `[ui]` — UI behavior.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    /// Show the floating overlay.
    pub overlay: bool,
    /// Last saved desktop X coordinate, if the user moved the overlay.
    pub position_x: Option<i32>,
    /// Last saved desktop Y coordinate, if the user moved the overlay.
    pub position_y: Option<i32>,
    /// Prefer a high-contrast overlay palette.
    pub high_contrast: bool,
    /// Global start/stop hotkey, e.g. `"Ctrl+Alt+Space"`.
    pub hotkey: String,
    /// Show the live (not yet final) words in a small bubble next to the
    /// text cursor (caret) of the field being dictated into. Falls back to
    /// the mouse pointer when the application exposes no caret.
    pub caret_preview: bool,
}

/// `[processing]` — deterministic medical text processing.
///
/// The pipeline is the Rust port of the verified text-processing behavior
/// (`src/processing/`): Unicode/whitespace normalization, numeric and
/// negation protection, categorized terminology rules, BiDi views.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProcessingConfig {
    /// Run transcripts through the medical text pipeline.
    pub enabled: bool,
    /// Digit glyph policy: "ascii" (ported default), "persian" or "keep".
    pub digits: String,
    /// Opt-in for `context_dependent` terminology rules (default: off;
    /// unsafe rules can never be enabled).
    pub enable_context_dependent_terms: bool,
    /// Remove standalone hesitation fillers (اِم، اوم، um, uh, …) and
    /// adjacent exact word repeats (default: on). Never touches a number,
    /// dose, unit or negation, or a word next to one.
    pub remove_fillers: bool,
    /// How a terminology rule writes its term: "replace" (default since
    /// v0.3.3) writes only the English term; "bilingual" keeps the dictated
    /// Persian words and adds the English term after them in parentheses
    /// («فشار خون (BP)»). ASR-misrecognition fixes always replace.
    pub term_style: String,
    /// Show a review notice in the bubble when a finished sentence has an
    /// implausible vital sign, a lost temperature number, a garbled blood
    /// pressure or a suspicious abbreviation. Text is never changed.
    pub review_warnings: bool,
    /// With `review_warnings`: also notice every negation («ندارد», «نشد»).
    pub review_negations: bool,
}

impl ProcessingConfig {
    /// Parsed digit style (`digits`).
    pub fn digit_style(&self) -> crate::processing::DigitStyle {
        match self.digits.as_str() {
            "persian" => crate::processing::DigitStyle::Persian,
            "keep" => crate::processing::DigitStyle::Keep,
            _ => crate::processing::DigitStyle::Ascii,
        }
    }
}

/// `[injection]` — text injection behavior (Phase 6).
///
/// Delivery goes through [`crate::injection::Injector`]: Unicode SendInput
/// first, clipboard paste only as a controlled fallback; refused or
/// undelivered text always lands in the visible recovery buffer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InjectionConfig {
    /// When text is delivered: "streaming" (stable words of the open
    /// sentence are typed while speaking, already processed, append-only;
    /// the rest follows when the sentence is committed) | "live" (each
    /// finished sentence is typed as soon as it is committed, append-only)
    /// | "on_stop" (everything is typed once, at Stop).
    pub mode: String,
    /// Where live sentences go: "follow_focus" (each sentence goes to the
    /// text field focused when it is ready; invalid targets hold it in a
    /// pending queue) | "locked" (only the field focused at Start; a focus
    /// change parks the rest for recovery). On-stop mode always uses the
    /// field focused at Start.
    pub target: String,
    /// Delivery strategy: "auto" | "sendinput" | "clipboard".
    pub strategy: String,
    /// Allow the controlled clipboard fallback after SendInput failures.
    pub clipboard_fallback: bool,
    /// Applications (lower-case executable names, e.g. "chrome.exe") whose
    /// UI Automation text fields may receive text; "*" = every application
    /// that is not denied. Classic Win32 edit controls are accepted in any
    /// application that is not denied.
    pub allow_apps: Vec<String>,
    /// Applications that never receive text (wins over `allow_apps`).
    pub deny_apps: Vec<String>,
    /// `mode = "streaming"`: how long (ms) a word of the open sentence must
    /// stay unchanged in the recognizer's hypothesis before it is typed.
    pub stream_stable_ms: u64,
    /// `target = "follow_focus"`: how long (ms) a sentence waits for a
    /// valid text field before it is kept as untyped text (recovery store)
    /// and the user is told; 0 = wait until Stop.
    pub pending_hold_ms: u64,
    /// `mode = "streaming"`: what happens when a sentence's final text no
    /// longer continues what was typed while speaking: "replace" (erase,
    /// with Backspace, only the diverged tail of the text Sones itself
    /// typed in that sentence, then type the final rest; only when the
    /// same field is still focused, there was no user input since, the
    /// tail is short and contains no number or negation) | "append" (never
    /// erase: type the final words after the common prefix).
    pub stream_correction: String,
    /// `stream_correction = "replace"`: most characters one correction may
    /// erase (0 = never erase). Longer corrections append instead.
    pub stream_max_backspace: usize,
    /// Extra window classes treated like classic EDIT/RichEdit controls
    /// (opt-in, default empty). Browsers, Word and Windows 11 Notepad are
    /// already accepted through their editable UI Automation element, which
    /// also reports `IsPassword`; listing a class here skips the editable
    /// check for it (password, deny-list and elevation checks still apply).
    pub extra_target_classes: Vec<String>,
    /// Window classes (case-insensitive) that receive text one character
    /// at a time with `paced_delay_ms` between characters. Default: the
    /// Windows 11 Notepad editor (`RichEditD2DPT`), which typed the last
    /// character of a fast batch for every key («مممممم» for «می‌کنم»).
    pub paced_classes: Vec<String>,
    /// Pause between characters for `paced_classes` (ms, 0..=200;
    /// 0 = no pacing).
    pub paced_delay_ms: u64,
}

impl InjectionConfig {
    /// The application allow/deny policy for the injector.
    pub fn target_policy(&self) -> crate::injection::TargetPolicy {
        crate::injection::TargetPolicy {
            allow_apps: self
                .allow_apps
                .iter()
                .map(|a| a.trim().to_ascii_lowercase())
                .collect(),
            deny_apps: self
                .deny_apps
                .iter()
                .map(|a| a.trim().to_ascii_lowercase())
                .collect(),
        }
    }

    /// True when text is delivered during dictation (`mode = "live"` or
    /// `"streaming"`).
    pub fn live(&self) -> bool {
        self.mode == "live" || self.mode == "streaming"
    }

    /// True when stable words of the open sentence are typed while the
    /// user is still speaking (`mode = "streaming"`).
    pub fn streaming(&self) -> bool {
        self.mode == "streaming"
    }

    /// True when a diverged streamed sentence may be corrected with
    /// Backspace (`stream_correction = "replace"` and a non-zero cap).
    pub fn stream_replace(&self) -> bool {
        self.stream_correction == "replace" && self.stream_max_backspace > 0
    }

    /// True when live sentences follow the focused text field
    /// (`target = "follow_focus"`).
    pub fn follow_focus(&self) -> bool {
        self.target == "follow_focus"
    }

    /// Parsed delivery strategy (`strategy`).
    pub fn strategy(&self) -> crate::injection::Strategy {
        match self.strategy.as_str() {
            "sendinput" => crate::injection::Strategy::SendInputOnly,
            "clipboard" => crate::injection::Strategy::ClipboardOnly,
            _ => crate::injection::Strategy::Auto,
        }
    }
}

impl Default for Config {
    /// Built-in defaults. Kept as plain construction (not a TOML parse) so
    /// serde's `#[serde(default)]` can call it while parsing without
    /// recursing; the test `defaults_match_default_toml` pins these values
    /// to `config/default.toml`.
    fn default() -> Self {
        Self {
            app: AppConfig::default(),
            log: LogConfig::default(),
            audio: AudioConfig::default(),
            asr: AsrConfig::default(),
            session: SessionConfig::default(),
            processing: ProcessingConfig::default(),
            injection: InjectionConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            name: "sones".into(),
            language: "fa".into(),
        }
    }
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "info".into(),
        }
    }
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            device: "default".into(),
            block_ms: 80,
            queue_capacity_ms: 2000,
            shutdown: crate::audio::ShutdownPolicy::Drain,
            highpass: true,
            highpass_hz: 80.0,
        }
    }
}

impl Default for AsrConfig {
    fn default() -> Self {
        Self {
            engine: "tinyasr".into(),
            model: PathBuf::from("models/en-fa.tzf"),
            vad: PathBuf::from("models/silero_vad.onnx"),
            para: PathBuf::from("models/tinypar.tpar"),
            para_live: false,
            profile: "balanced".into(),
            start_lang: "fa".into(),
            beam: None,
            threads: None,
            low_cpu: None,
            decode_rtf: 0.1,
            biasing: BiasingConfig::default(),
        }
    }
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            eou_policy: "signal".into(),
            eou_min_p: 0.8,
            silence_fallback_ms: 1200,
            force_silence_fallback: false,
            shutdown: crate::audio::ShutdownPolicy::Drain,
            transcript_max_words: 10_000,
        }
    }
}

impl Default for ProcessingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            digits: "ascii".into(),
            enable_context_dependent_terms: false,
            remove_fillers: true,
            term_style: "replace".into(),
            review_warnings: true,
            review_negations: true,
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            overlay: true,
            position_x: Some(24),
            position_y: Some(24),
            high_contrast: false,
            hotkey: crate::ui::hotkey::DEFAULT_HOTKEY.to_string(),
            caret_preview: true,
        }
    }
}

impl Default for InjectionConfig {
    fn default() -> Self {
        Self {
            mode: "live".into(),
            target: "follow_focus".into(),
            strategy: "auto".into(),
            clipboard_fallback: true,
            allow_apps: crate::injection::focus::DEFAULT_ALLOW_APPS
                .iter()
                .map(|a| a.to_string())
                .collect(),
            deny_apps: crate::injection::focus::DEFAULT_DENY_APPS
                .iter()
                .map(|a| a.to_string())
                .collect(),
            stream_stable_ms: 1200,
            pending_hold_ms: 3000,
            stream_correction: "replace".into(),
            stream_max_backspace: 60,
            extra_target_classes: Vec::new(),
            paced_classes: vec!["RichEditD2DPT".into()],
            paced_delay_ms: 10,
        }
    }
}

impl Config {
    /// Load configuration using the resolution order documented on this
    /// module. Missing files fall back to the built-in defaults; an existing
    /// but invalid file is an error (never silently ignored).
    pub fn load(path: Option<&Path>) -> crate::Result<Config> {
        let explicit = path.map(|p| p.to_path_buf());
        let candidate = match explicit {
            Some(p) => Some(p),
            None => match std::env::var_os("SONES_CONFIG") {
                Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
                _ => {
                    let p = default_config_path();
                    p.is_file().then_some(p)
                }
            },
        };
        let config = match candidate {
            Some(p) => Config::from_file(&p)?,
            None => Config::default(),
        };
        config.validate()?;
        Ok(config)
    }

    /// Parse one TOML file over the built-in defaults.
    pub fn from_file(path: &Path) -> std::result::Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        Config::from_toml_str(&text).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Parse TOML text over the built-in defaults.
    pub fn from_toml_str(text: &str) -> Result<Config, toml::de::Error> {
        // `#[serde(default)]` on every level fills omitted keys from
        // Default::default(); deny_unknown_fields rejects typos.
        toml::from_str(text)
    }

    /// Save the full validated preference document to a local TOML file.
    /// The parent directory is created when needed. Transcript/recovery text
    /// is never written by this method.
    pub fn save_to(&self, path: &Path) -> crate::Result<()> {
        self.validate()?;
        let text = toml::to_string_pretty(self)
            .map_err(|err| crate::error::Error::Platform(format!("serialize config: {err}")))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
        Ok(())
    }

    /// Check cross-field invariants and documented value ranges.
    pub fn validate(&self) -> std::result::Result<(), ConfigError> {
        let invalid = |field: &str, reason: &str| ConfigError::Invalid {
            field: field.to_string(),
            reason: reason.to_string(),
        };
        match self.app.language.as_str() {
            "" | "auto" => {}
            other => {
                // One code ("fa"), several ("fa,en"), or "auto"/"" for all
                // the model's languages. Codes are BCP-47-like tags; the
                // engine verifies them against the model file at load.
                let ok = other.split(',').all(|code| {
                    let code = code.trim();
                    !code.is_empty()
                        && code
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                });
                if !ok {
                    return Err(invalid(
                        "app.language",
                        &format!(
                            "must be \"auto\" or comma-separated language codes, got \"{other}\""
                        ),
                    ));
                }
            }
        }
        match self.log.level.as_str() {
            "off" | "error" | "warn" | "info" | "debug" | "trace" => {}
            other => {
                return Err(invalid(
                    "log.level",
                    &format!("must be off|error|warn|info|debug|trace, got \"{other}\""),
                ));
            }
        }
        if self.audio.block_ms < 10 || self.audio.block_ms > 1000 {
            return Err(invalid("audio.block_ms", "must be between 10 and 1000"));
        }
        if !(100..=60_000).contains(&self.audio.queue_capacity_ms) {
            return Err(invalid(
                "audio.queue_capacity_ms",
                "must be between 100 and 60000",
            ));
        }
        match self.asr.engine.as_str() {
            "tinyasr" | "null" => {}
            other => {
                return Err(invalid(
                    "asr.engine",
                    &format!("must be \"tinyasr\" or \"null\", got \"{other}\""),
                ));
            }
        }
        if AsrProfile::parse(&self.asr.profile).is_none() {
            return Err(invalid(
                "asr.profile",
                &format!(
                    "must be quality|balanced|low_end, got \"{}\"",
                    self.asr.profile
                ),
            ));
        }
        if self.asr.beam.is_some_and(|beam| !(1..=16).contains(&beam)) {
            return Err(invalid("asr.beam", "must be between 1 and 16"));
        }
        if self
            .asr
            .threads
            .is_some_and(|threads| !(1..=64).contains(&threads))
        {
            return Err(invalid("asr.threads", "must be between 1 and 64"));
        }
        if !self
            .asr
            .start_lang
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(invalid(
                "asr.start_lang",
                "must be one language code (e.g. \"fa\") or empty",
            ));
        }
        if !(0.01..=2.0).contains(&self.asr.decode_rtf) {
            return Err(invalid("asr.decode_rtf", "must be between 0.01 and 2.0"));
        }
        let b = &self.asr.biasing;
        if !(b.weight > 0.0 && b.weight <= 2.0) {
            return Err(invalid("asr.biasing.weight", "must be in (0, 2]"));
        }
        if !(0.0..=5.0).contains(&b.completion) {
            return Err(invalid("asr.biasing.completion", "must be between 0 and 5"));
        }
        if !(b.max_boost > 0.0 && b.max_boost <= 10.0) {
            return Err(invalid("asr.biasing.max_boost", "must be in (0, 10]"));
        }
        if !(0.5..=1.0).contains(&b.max_blank_prob) {
            return Err(invalid(
                "asr.biasing.max_blank_prob",
                "must be between 0.5 and 1.0",
            ));
        }
        if !(-20.0..=0.0).contains(&b.min_token_logp) {
            return Err(invalid(
                "asr.biasing.min_token_logp",
                "must be between -20 and 0",
            ));
        }
        match self.session.eou_policy.as_str() {
            "record" | "signal" | "auto-stop" => {}
            other => {
                return Err(invalid(
                    "session.eou_policy",
                    &format!("must be record|signal|auto-stop, got \"{other}\""),
                ));
            }
        }
        if !(0.0..=1.0).contains(&self.session.eou_min_p) {
            return Err(invalid("session.eou_min_p", "must be between 0.0 and 1.0"));
        }
        if self.session.silence_fallback_ms < 200 || self.session.silence_fallback_ms > 10_000 {
            return Err(invalid(
                "session.silence_fallback_ms",
                "must be between 200 and 10000",
            ));
        }
        if !(100..=1_000_000).contains(&self.session.transcript_max_words) {
            return Err(invalid(
                "session.transcript_max_words",
                "must be between 100 and 1000000",
            ));
        }
        if !(20.0..=300.0).contains(&self.audio.highpass_hz) {
            return Err(invalid("audio.highpass_hz", "must be between 20 and 300"));
        }
        if self.asr.engine == "tinyasr" && self.asr.model.as_os_str().is_empty() {
            return Err(invalid(
                "asr.model",
                "must name a model file when asr.engine = \"tinyasr\"",
            ));
        }
        match self.processing.digits.as_str() {
            "ascii" | "persian" | "keep" => {}
            other => {
                return Err(invalid(
                    "processing.digits",
                    &format!("must be ascii|persian|keep, got \"{other}\""),
                ));
            }
        }
        match self.injection.mode.as_str() {
            "streaming" | "live" | "on_stop" => {}
            other => {
                return Err(invalid(
                    "injection.mode",
                    &format!("must be streaming|live|on_stop, got \"{other}\""),
                ));
            }
        }
        if self.injection.pending_hold_ms > 60_000 {
            return Err(invalid(
                "injection.pending_hold_ms",
                "must be between 0 and 60000",
            ));
        }
        if !(100..=10_000).contains(&self.injection.stream_stable_ms) {
            return Err(invalid(
                "injection.stream_stable_ms",
                "must be between 100 and 10000",
            ));
        }
        match self.injection.stream_correction.as_str() {
            "replace" | "append" => {}
            other => {
                return Err(invalid(
                    "injection.stream_correction",
                    &format!("must be replace|append, got \"{other}\""),
                ));
            }
        }
        if self.injection.stream_max_backspace > 500 {
            return Err(invalid(
                "injection.stream_max_backspace",
                "must be between 0 and 500",
            ));
        }
        if self
            .injection
            .extra_target_classes
            .iter()
            .any(|c| c.trim().is_empty() || c.len() > 255)
        {
            return Err(invalid(
                "injection.extra_target_classes",
                "class names must be non-empty and at most 255 characters",
            ));
        }
        if self
            .injection
            .paced_classes
            .iter()
            .any(|c| c.trim().is_empty() || c.len() > 255)
        {
            return Err(invalid(
                "injection.paced_classes",
                "class names must be non-empty and at most 255 characters",
            ));
        }
        if self.injection.paced_delay_ms > 200 {
            return Err(invalid(
                "injection.paced_delay_ms",
                "must be between 0 and 200",
            ));
        }
        match self.processing.term_style.as_str() {
            "bilingual" | "replace" => {}
            other => {
                return Err(invalid(
                    "processing.term_style",
                    &format!("must be bilingual|replace, got \"{other}\""),
                ));
            }
        }
        match self.injection.target.as_str() {
            "follow_focus" | "locked" => {}
            other => {
                return Err(invalid(
                    "injection.target",
                    &format!("must be follow_focus|locked, got \"{other}\""),
                ));
            }
        }
        match self.injection.strategy.as_str() {
            "auto" | "sendinput" | "clipboard" => {}
            other => {
                return Err(invalid(
                    "injection.strategy",
                    &format!("must be auto|sendinput|clipboard, got \"{other}\""),
                ));
            }
        }
        for (field, list) in [
            ("injection.allow_apps", &self.injection.allow_apps),
            ("injection.deny_apps", &self.injection.deny_apps),
        ] {
            for app in list {
                let app = app.trim();
                if app.is_empty() || app.contains(['\\', '/', ':']) {
                    return Err(invalid(
                        field,
                        &format!(
                            "entries must be executable file names like \"chrome.exe\" or \"*\", got \"{app}\""
                        ),
                    ));
                }
            }
        }
        if self.injection.strategy == "clipboard" && !self.injection.clipboard_fallback {
            return Err(invalid(
                "injection.clipboard_fallback",
                "must be true when strategy = \"clipboard\"",
            ));
        }
        for (field, coordinate) in [
            ("ui.position_x", self.ui.position_x),
            ("ui.position_y", self.ui.position_y),
        ] {
            if coordinate.is_some_and(|value| !(-100_000..=100_000).contains(&value)) {
                return Err(invalid(
                    field,
                    "coordinate must be between -100000 and 100000",
                ));
            }
        }
        if let Err(err) = crate::ui::hotkey::Hotkey::parse(&self.ui.hotkey) {
            return Err(invalid("ui.hotkey", &err.to_string()));
        }
        Ok(())
    }
}

/// Platform configuration directory for Sones.
pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Sones")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".").join(".config"))
            .join("sones")
    }
}

/// Machine-local data directory for state that must not roam with the
/// user profile (pending recovery text): `%LOCALAPPDATA%\\Sones` on
/// Windows, `$XDG_DATA_HOME/sones` elsewhere.
pub fn local_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Sones")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".").join(".local").join("share"))
            .join("sones")
    }
}

/// A relative `path` that does not exist under the working directory but
/// does exist under `base` is returned joined to `base`; anything else
/// (absolute, empty, present in the working directory, or missing in both
/// places) is returned unchanged so errors still name the configured path.
pub fn resolve_beside(path: &Path, base: &Path) -> PathBuf {
    if path.as_os_str().is_empty() || path.is_absolute() || path.exists() {
        return path.to_path_buf();
    }
    let candidate = base.join(path);
    if candidate.exists() {
        candidate
    } else {
        path.to_path_buf()
    }
}

/// Default location of the user configuration file.
pub fn default_config_path() -> PathBuf {
    config_dir().join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_defaults_parse_and_validate() {
        let cfg = Config::default();
        assert_eq!(cfg.app.language, "fa");
        assert_eq!(cfg.asr.profile, "balanced");
        assert_eq!(cfg.asr.effective_beam(), 4);
        assert_eq!(cfg.asr.start_lang, "fa");
        assert_eq!(cfg.asr.para, PathBuf::from("models/tinypar.tpar"));
        assert_eq!(cfg.session.silence_fallback_ms, 1200);
        cfg.validate().expect("defaults are valid");
    }

    #[test]
    fn paced_classes_default_to_the_windows_11_notepad_editor() {
        let cfg = Config::default();
        assert_eq!(
            cfg.injection.paced_classes,
            vec!["RichEditD2DPT".to_string()]
        );
        assert_eq!(cfg.injection.paced_delay_ms, 10);
        let cfg = Config::from_toml_str("[injection]\npaced_delay_ms = 0\n").unwrap();
        assert_eq!(cfg.injection.paced_delay_ms, 0);
        let cfg = Config::from_toml_str("[injection]\npaced_delay_ms = 201\n").unwrap();
        assert!(cfg.validate().is_err());
        let cfg = Config::from_toml_str("[injection]\npaced_classes = [\" \"]\n").unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn stream_correction_is_validated() {
        let cfg = Config::default();
        assert_eq!(cfg.injection.stream_correction, "replace");
        assert_eq!(cfg.injection.stream_max_backspace, 60);
        assert!(cfg.injection.stream_replace());
        let cfg = Config::from_toml_str("[injection]\nstream_correction = \"append\"\n").unwrap();
        assert!(!cfg.injection.stream_replace());
        let cfg = Config::from_toml_str("[injection]\nstream_max_backspace = 0\n").unwrap();
        assert!(!cfg.injection.stream_replace());
        let err = Config::from_toml_str("[injection]\nstream_correction = \"erase\"\n")
            .unwrap()
            .validate()
            .unwrap_err();
        assert!(err.to_string().contains("stream_correction"), "{err}");
        let err = Config::from_toml_str("[injection]\nstream_max_backspace = 9999\n")
            .unwrap()
            .validate()
            .unwrap_err();
        assert!(err.to_string().contains("stream_max_backspace"), "{err}");
    }

    #[test]
    fn biasing_defaults_and_validation() {
        let cfg = Config::default();
        assert!(cfg.asr.biasing.enabled);
        assert!(cfg.asr.biasing.guard);
        assert!(cfg.asr.biasing.lexicon.as_os_str().is_empty());
        let off = Config::from_toml_str("[asr.biasing]\nenabled = false\n").unwrap();
        assert!(!off.asr.biasing.enabled);
        off.validate().unwrap();
        for bad in [
            "weight = 0.0",
            "weight = 3.0",
            "max_boost = 50.0",
            "max_blank_prob = 0.1",
            "min_token_logp = 1.0",
            "completion = -1.0",
        ] {
            let err = Config::from_toml_str(&format!("[asr.biasing]\n{bad}\n"))
                .unwrap()
                .validate()
                .unwrap_err();
            assert!(err.to_string().contains("asr.biasing"), "{bad}: {err}");
        }
        // a saved configuration round-trips with the sub-table
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert_eq!(Config::from_toml_str(&text).unwrap(), cfg);
    }

    #[test]
    fn defaults_match_default_toml() {
        // Guards the split between Default::default() and config/default.toml:
        // the embedded TOML must describe exactly the constructed defaults.
        let parsed: Config = toml::from_str(DEFAULT_TOML).expect("default.toml is valid");
        assert_eq!(parsed, Config::default());
    }

    #[test]
    fn partial_file_fills_missing_fields_with_defaults() {
        let cfg = Config::from_toml_str("[app]\nlanguage = \"en\"\n").unwrap();
        assert_eq!(cfg.app.language, "en");
        // untouched fields keep defaults
        assert_eq!(cfg.asr.effective_beam(), 4);
        assert_eq!(cfg.audio.block_ms, 80);
        cfg.validate().unwrap();
    }

    #[test]
    fn injection_mode_defaults_to_live_and_is_validated() {
        let cfg = Config::default();
        assert_eq!(cfg.injection.mode, "live");
        assert!(cfg.injection.live() && !cfg.injection.streaming());
        assert_eq!(cfg.injection.stream_stable_ms, 1200);
        let cfg = Config::from_toml_str("[injection]\nmode = \"streaming\"\n").unwrap();
        assert!(cfg.injection.live() && cfg.injection.streaming());
        let cfg = Config::from_toml_str("[injection]\nmode = \"live\"\n").unwrap();
        assert!(cfg.injection.live() && !cfg.injection.streaming());
        assert_eq!(Config::default().injection.pending_hold_ms, 3000);
        let err = Config::from_toml_str("[injection]\npending_hold_ms = 60001\n")
            .unwrap()
            .validate()
            .expect_err("pending_hold_ms above a minute");
        assert!(err.to_string().contains("pending_hold_ms"), "{err}");
        let err = Config::from_toml_str("[injection]\nstream_stable_ms = 5\n")
            .unwrap()
            .validate()
            .unwrap_err();
        assert!(err.to_string().contains("stream_stable_ms"), "{err}");
        let err = Config::from_toml_str("[processing]\nterm_style = \"both\"\n")
            .unwrap()
            .validate()
            .unwrap_err();
        assert!(err.to_string().contains("term_style"), "{err}");
        assert_eq!(Config::default().processing.term_style, "replace");
        // Browsers are reached through UI Automation (with IsPassword), not
        // through class names that skip the editable check.
        assert!(Config::default().injection.extra_target_classes.is_empty());
        assert!(cfg.injection.live());
        let cfg = Config::from_toml_str("[injection]\nmode = \"on_stop\"\n").unwrap();
        cfg.validate().unwrap();
        assert!(!cfg.injection.live());
        let cfg = Config::from_toml_str("[injection]\nmode = \"word\"\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("injection.mode"), "{err}");
    }

    #[test]
    fn injection_target_defaults_to_follow_focus_and_is_validated() {
        let cfg = Config::default();
        assert_eq!(cfg.injection.target, "follow_focus");
        assert!(cfg.injection.follow_focus());
        let cfg = Config::from_toml_str("[injection]\ntarget = \"locked\"\n").unwrap();
        cfg.validate().unwrap();
        assert!(!cfg.injection.follow_focus());
        let cfg = Config::from_toml_str("[injection]\ntarget = \"anywhere\"\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("injection.target"), "{err}");
    }

    #[test]
    fn injection_app_lists_have_safe_defaults_and_are_validated() {
        let cfg = Config::default();
        assert_eq!(cfg.injection.allow_apps, vec!["*".to_string()]);
        for denied in ["cmd.exe", "windowsterminal.exe", "keepass.exe", "mstsc.exe"] {
            assert!(
                cfg.injection.deny_apps.iter().any(|a| a == denied),
                "{denied} must be denied by default"
            );
        }
        let policy = cfg.injection.target_policy();
        assert!(policy.denied("CMD.EXE"));
        assert!(policy.allows_uia("chrome.exe"));
        let cfg =
            Config::from_toml_str("[injection]\nallow_apps = [\"Chrome.exe\"]\ndeny_apps = []\n")
                .unwrap();
        cfg.validate().unwrap();
        let policy = cfg.injection.target_policy();
        assert!(policy.allows_uia("chrome.exe"));
        assert!(!policy.allows_uia("winword.exe"));
        assert!(!policy.denied("cmd.exe"));
        for bad in ["\"\"", "\"C:\\\\x\\\\cmd.exe\""] {
            let cfg =
                Config::from_toml_str(&format!("[injection]\ndeny_apps = [{bad}]\n")).unwrap();
            let err = cfg.validate().unwrap_err();
            assert!(err.to_string().contains("injection.deny_apps"), "{err}");
        }
    }

    #[test]
    fn asr_profiles_set_presets_and_explicit_keys_override_them() {
        let quality = Config::from_toml_str("[asr]\nprofile = \"quality\"\n").unwrap();
        quality.validate().unwrap();
        assert_eq!(quality.asr.effective_beam(), 8);
        assert_eq!(
            quality.asr.effective_threads(),
            crate::asr::physical_cores()
        );
        assert!(!quality.asr.effective_low_cpu());

        let balanced = Config::default();
        assert_eq!(balanced.asr.effective_beam(), 4);
        assert_eq!(balanced.asr.effective_threads(), 2);
        assert!(!balanced.asr.effective_low_cpu());

        let low = Config::from_toml_str("[asr]\nprofile = \"low_end\"\n").unwrap();
        assert_eq!(low.asr.effective_beam(), 2);
        assert_eq!(low.asr.effective_threads(), 1);
        assert!(low.asr.effective_low_cpu());

        // Explicit keys win over the preset, including values equal to
        // another preset's.
        let mixed =
            Config::from_toml_str("[asr]\nprofile = \"low_end\"\nbeam = 4\nlow_cpu = false\n")
                .unwrap();
        mixed.validate().unwrap();
        assert_eq!(mixed.asr.effective_beam(), 4);
        assert_eq!(mixed.asr.effective_threads(), 1);
        assert!(!mixed.asr.effective_low_cpu());

        let err = Config::from_toml_str("[asr]\nprofile = \"turbo\"\n")
            .unwrap()
            .validate()
            .unwrap_err();
        assert!(err.to_string().contains("asr.profile"), "{err}");
        assert_eq!(
            AsrProfile::Quality.preset(0).threads,
            1,
            "at least one thread"
        );
    }

    #[test]
    fn remove_fillers_defaults_on_and_can_be_disabled() {
        assert!(Config::default().processing.remove_fillers);
        let cfg = Config::from_toml_str("[processing]\nremove_fillers = false\n").unwrap();
        assert!(!cfg.processing.remove_fillers);
    }

    #[test]
    fn asr_start_lang_is_validated() {
        let cfg = Config::from_toml_str("[asr]\nstart_lang = \"en\"\n").unwrap();
        cfg.validate().unwrap();
        let cfg = Config::from_toml_str("[asr]\nstart_lang = \"fa,en\"\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("asr.start_lang"), "{err}");
    }

    #[test]
    fn saved_preferences_do_not_pin_preset_values() {
        // A preference save must not freeze the preset into explicit keys.
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        assert!(!text.contains("beam"), "{text}");
        let back = Config::from_toml_str(&text).unwrap();
        assert_eq!(back, Config::default());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let err = Config::from_toml_str("[app]\nlangauge = \"en\"\n").unwrap_err();
        assert!(
            err.to_string().contains("langauge"),
            "error should name the bad key: {err}"
        );
    }

    #[test]
    fn relative_paths_resolve_beside_a_base_only_when_missing_locally() {
        let base = std::env::temp_dir().join(format!("sones-beside-{}", std::process::id()));
        std::fs::create_dir_all(base.join("models")).unwrap();
        std::fs::write(base.join("models/only-here.bin"), b"x").unwrap();
        let rel = Path::new("models/only-here.bin");
        assert_eq!(resolve_beside(rel, &base), base.join(rel));
        let missing = Path::new("models/nowhere.bin");
        assert_eq!(resolve_beside(missing, &base), missing.to_path_buf());
        assert_eq!(resolve_beside(Path::new(""), &base), PathBuf::new());
        assert_eq!(
            resolve_beside(Path::new("Cargo.toml"), &base),
            PathBuf::from("Cargo.toml")
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn invalid_values_are_rejected() {
        // Language codes are arbitrary BCP-47-ish tokens now; the engine
        // verifies them against the model at load. Malformed specs fail.
        let cfg = Config::from_toml_str("[app]\nlanguage = \"de!fr\"\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("app.language"), "got: {err}");

        let cfg = Config::from_toml_str("[ui]\nhotkey = \"Shift+A\"\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("ui.hotkey"), "got: {err}");

        let cfg = Config::from_toml_str("[asr]\nbeam = 0\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("asr.beam"), "got: {err}");

        let cfg = Config::from_toml_str("[asr]\ndecode_rtf = 9.0\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("asr.decode_rtf"), "got: {err}");

        let cfg = Config::from_toml_str("[audio]\nhighpass_hz = 5.0\n").unwrap();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("audio.highpass_hz"), "got: {err}");
    }

    #[test]
    fn audio_front_end_defaults_on_and_can_be_disabled() {
        let cfg = Config::default();
        assert!(cfg.audio.highpass);
        assert_eq!(cfg.audio.highpass_hz, 80.0);
        assert!(!cfg.asr.para_live);
        let cfg = Config::from_toml_str("[audio]\nhighpass = false\n").unwrap();
        cfg.validate().unwrap();
        assert!(!cfg.audio.highpass);
    }

    #[test]
    fn language_specs_are_validated_by_shape() {
        for spec in ["fa", "en", "fa,en", "auto", "uz_cyrillic", ""] {
            let cfg = Config::from_toml_str(&format!("[app]\nlanguage = \"{spec}\"\n")).unwrap();
            cfg.validate().unwrap();
        }
    }

    #[test]
    fn ui_position_is_validated_and_preferences_round_trip() {
        let mut config = Config::default();
        config.ui.position_x = Some(480);
        config.ui.position_y = Some(120);
        let dir = std::env::temp_dir().join(format!(
            "sones-config-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("config.toml");
        config.save_to(&path).unwrap();
        let loaded = Config::from_file(&path).unwrap();
        assert_eq!(loaded.ui.position_x, Some(480));
        assert_eq!(loaded.ui.position_y, Some(120));
        let _ = std::fs::remove_dir_all(dir);

        config.ui.position_x = Some(i32::MAX);
        assert!(config.validate().is_err());
    }

    #[test]
    fn missing_file_is_an_error_when_explicit() {
        let err = Config::from_file(Path::new("/nonexistent/config.toml")).unwrap_err();
        assert!(matches!(err, ConfigError::Read { .. }));
    }
}
