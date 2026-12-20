//! Third-party license inventory and distribution notices.
//!
//! Every dependency of this crate is listed here with its exact SPDX
//! license as declared by the upstream project (the same string is in the
//! vendored `third_party/*/Cargo.toml`). [`report`] renders the inventory;
//! [`copyleft_components`] lists everything that constrains how the built
//! binary may be distributed.
//!
//! ## Distribution
//!
//! The ASR engine `tinyasr` (code **and** model files) is
//! **GPL-3.0-or-later** and is linked into the binary, so Sones itself is
//! licensed GPL-3.0-or-later (`LICENSE`). Whoever distributes the binary
//! must ship these notices with it and offer the complete corresponding
//! source. The release workflow does both. This module records the facts;
//! it is not legal advice.

/// A third-party component used by this application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    /// Component name as published.
    pub component: &'static str,
    /// Version (or commit pin) vendored into `third_party/`.
    pub version: &'static str,
    /// SPDX license expression as declared upstream.
    pub license: &'static str,
    /// Where the source came from.
    pub source: &'static str,
    /// Why this crate depends on it.
    pub reason: &'static str,
}

/// License of this application's own code (`LICENSE` in the repository
/// root). GPL-3.0-or-later is required to distribute the binary because the
/// compiled-in TinyASR engine and its models are GPL-3.0-or-later.
pub const APP_LICENSE: &str =
    "GPL-3.0-or-later (see LICENSE; source: https://github.com/AmiraliGhamkhar/sones)";

/// Runtime model assets loaded at deployment time (not compiled into the
/// binary, but distributed alongside it — their licenses travel with them).
pub const MODEL_NOTICES: &[Notice] = &[
    Notice {
        component: "tinyasr models (en-fa.tzf, tinypar.tpar, tinylid.bin)",
        version: "commit 8ca4715e57fce38e7e48a3fc2558776dd29b1d53",
        license: "GPL-3.0-or-later",
        source: "https://github.com/dkaraush/tinyasr (models/)",
        reason: "recognition models for Persian/English dictation",
    },
    Notice {
        component: "Silero VAD (silero_vad.onnx)",
        version: "v5/v6 (as shipped in tinyasr models/)",
        license: "MIT",
        source: "https://github.com/snakers4/silero-vad",
        reason: "voice-activity detection for sentence segmentation",
    },
    Notice {
        component: "YODAS v3 dataset (training data of the en-fa model)",
        version: "ESPnet YODAS v3",
        license: "CC BY 3.0 (attribution)",
        source: "https://huggingface.co/datasets/espnet/yodas3",
        reason: "models were trained primarily on this corpus; keep per-source attribution",
    },
];

/// Compiled-in dependencies, pinned in Cargo.toml and vendored under
/// `third_party/`.
pub const NOTICES: &[Notice] = &[
    Notice {
        component: "tinyasr",
        version: "commit 8ca4715e57fce38e7e48a3fc2558776dd29b1d53 + sones patch (2026-12-20)",
        license: "GPL-3.0-or-later",
        source: "https://github.com/dkaraush/tinyasr",
        reason: "offline streaming ASR engine (asr::tiny); modified by sones: contextual-biasing hook, third_party/tinyasr/PATCHES.md",
    },
    Notice {
        component: "unicode-normalization",
        version: "0.1.24",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/unicode-rs/unicode-normalization",
        reason: "UAX #15 NFKC normalization for the text pipeline (processing::normalize)",
    },
    Notice {
        component: "tinyvec",
        version: "1.13.3",
        license: "MIT OR Apache-2.0 OR Zlib",
        source: "https://github.com/Lokathor/tinyvec",
        reason: "dependency of unicode-normalization (decomposition buffers)",
    },
    Notice {
        component: "aho-corasick",
        version: "1.1.4",
        license: "Unlicense OR MIT",
        source: "https://github.com/BurntSushi/aho-corasick",
        reason: "multi-pattern automaton for the terminology matcher (processing::fst)",
    },
    Notice {
        component: "tracing",
        version: "0.1.44",
        license: "MIT",
        source: "https://github.com/tokio-rs/tracing",
        reason: "structured logging macros (diagnostics)",
    },
    Notice {
        component: "tracing-core",
        version: "0.1.36",
        license: "MIT",
        source: "https://github.com/tokio-rs/tracing",
        reason: "core of the tracing logging facade",
    },
    Notice {
        component: "tracing-subscriber",
        version: "0.3.23",
        license: "MIT",
        source: "https://github.com/tokio-rs/tracing",
        reason: "log formatting and the stderr writer (diagnostics)",
    },
    Notice {
        component: "pin-project-lite",
        version: "0.2.19",
        license: "Apache-2.0 OR MIT",
        source: "https://github.com/taiki-e/pin-project-lite",
        reason: "transitive (tracing)",
    },
    Notice {
        component: "sharded-slab",
        version: "0.1.7",
        license: "MIT",
        source: "https://github.com/hawkw/sharded-slab",
        reason: "transitive (tracing-subscriber registry)",
    },
    Notice {
        component: "lazy_static",
        version: "1.5.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/rust-lang-nursery/lazy-static.rs",
        reason: "transitive (sharded-slab)",
    },
    Notice {
        component: "once_cell",
        version: "1.21.4",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/matklad/once_cell",
        reason: "transitive (tracing-core)",
    },
    Notice {
        component: "thread_local",
        version: "1.1.10",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/Amanieu/thread_local-rs",
        reason: "transitive (tracing-subscriber registry)",
    },
    Notice {
        component: "cfg-if",
        version: "1.0.5",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/rust-lang/cfg-if",
        reason: "transitive (thread_local)",
    },
    Notice {
        component: "serde",
        version: "1.0.229",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/serde-rs/serde",
        reason: "typed (de)serialization of the TOML configuration",
    },
    Notice {
        component: "serde_core",
        version: "1.0.229",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/serde-rs/serde",
        reason: "transitive (serde)",
    },
    Notice {
        component: "serde_derive",
        version: "1.0.229",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/serde-rs/serde",
        reason: "transitive (serde derive)",
    },
    Notice {
        component: "toml",
        version: "1.2.3+spec-1.1.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/toml-rs/toml",
        reason: "TOML configuration parsing (config)",
    },
    Notice {
        component: "toml_parser",
        version: "1.1.7+spec-1.1.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/toml-rs/toml",
        reason: "transitive (toml)",
    },
    Notice {
        component: "toml_writer",
        version: "1.2.0+spec-1.1.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/toml-rs/toml",
        reason: "transitive (toml)",
    },
    Notice {
        component: "toml_datetime",
        version: "1.1.3+spec-1.1.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/toml-rs/toml",
        reason: "transitive (toml)",
    },
    Notice {
        component: "serde_spanned",
        version: "1.1.3",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/toml-rs/toml",
        reason: "transitive (toml)",
    },
    Notice {
        component: "winnow",
        version: "1.0.5",
        license: "MIT",
        source: "https://github.com/winnow-rs/winnow",
        reason: "transitive (toml_parser)",
    },
    Notice {
        component: "thiserror",
        version: "2.0.21",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/dtolnay/thiserror",
        reason: "centralized error types (error)",
    },
    Notice {
        component: "thiserror-impl",
        version: "2.0.21",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/dtolnay/thiserror",
        reason: "transitive (thiserror)",
    },
    Notice {
        component: "syn",
        version: "3.0.10",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/dtolnay/syn",
        reason: "transitive (serde_derive, thiserror-impl)",
    },
    Notice {
        component: "quote",
        version: "1.0.47",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/dtolnay/quote",
        reason: "transitive (syn)",
    },
    Notice {
        component: "proc-macro2",
        version: "1.0.107",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/dtolnay/proc-macro2",
        reason: "transitive (syn)",
    },
    Notice {
        component: "unicode-ident",
        version: "1.0.27",
        license: "(MIT OR Apache-2.0) AND Unicode-3.0",
        source: "https://github.com/dtolnay/unicode-ident",
        reason: "transitive (proc-macro2)",
    },
    // --- Phase 2: native capture (CPAL / WASAPI) -------------------------
    Notice {
        component: "cpal",
        version: "0.18.2",
        license: "Apache-2.0",
        source: "https://github.com/RustAudio/cpal",
        reason: "microphone capture (feature `cpal`; WASAPI backend on Windows)",
    },
    Notice {
        component: "dasp_sample",
        version: "0.11.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/RustAudio/dasp",
        reason: "transitive (cpal; sample-type conversions)",
    },
    Notice {
        component: "alsa",
        version: "0.11.0",
        license: "Apache-2.0/MIT",
        source: "https://github.com/diwic/alsa-rs",
        reason: "transitive (cpal Linux backend)",
    },
    Notice {
        component: "alsa-sys",
        version: "0.4.0",
        license: "MIT",
        source: "https://github.com/diwic/alsa-sys",
        reason: "transitive (alsa)",
    },
    Notice {
        component: "libc",
        version: "0.2.191",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/rust-lang/libc",
        reason: "transitive (cpal, alsa)",
    },
    Notice {
        component: "bitflags",
        version: "2.13.2",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/bitflags/bitflags",
        reason: "transitive (alsa)",
    },
    Notice {
        component: "syn2",
        version: "2.0.119",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/dtolnay/syn",
        reason: "syn 2.x line for windows-implement/windows-interface (vendored as syn2)",
    },
    Notice {
        component: "windows",
        version: "0.62.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (cpal WASAPI backend)",
    },
    Notice {
        component: "windows-core",
        version: "0.62.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows)",
    },
    Notice {
        component: "windows-collections",
        version: "0.3.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows)",
    },
    Notice {
        component: "windows-future",
        version: "0.3.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows)",
    },
    Notice {
        component: "windows-numerics",
        version: "0.3.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows)",
    },
    Notice {
        component: "windows-threading",
        version: "0.2.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows-future)",
    },
    Notice {
        component: "windows-link",
        version: "0.2.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows-core)",
    },
    Notice {
        component: "windows-result",
        version: "0.4.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows-core)",
    },
    Notice {
        component: "windows-strings",
        version: "0.5.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows-core)",
    },
    Notice {
        component: "windows-implement",
        version: "0.60.0",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows-core; COM implement macro)",
    },
    Notice {
        component: "windows-interface",
        version: "0.59.1",
        license: "MIT OR Apache-2.0",
        source: "https://github.com/microsoft/windows-rs",
        reason: "transitive (windows-core; COM interface macro)",
    },
];

/// Components whose license constrains distribution of the compiled binary
/// (copyleft). Currently: the ASR engine and its models.
pub fn copyleft_components() -> Vec<&'static Notice> {
    NOTICES
        .iter()
        .chain(MODEL_NOTICES.iter())
        .filter(|n| n.license.contains("GPL"))
        .collect()
}

/// Render the full inventory as plain text (for `--licenses` output and
/// THIRD_PARTY files).
pub fn report() -> String {
    let mut out = String::new();
    out.push_str("Sones third-party components\n");
    out.push_str("============================\n\n");
    out.push_str("Application license: ");
    out.push_str(APP_LICENSE);
    out.push_str("\n\nCompiled-in dependencies:\n");
    for n in NOTICES {
        out.push_str(&format!(
            "- {} {}\n    license: {}\n    source: {}\n    used for: {}\n",
            n.component, n.version, n.license, n.source, n.reason
        ));
    }
    out.push_str("\nRuntime model assets:\n");
    for n in MODEL_NOTICES {
        out.push_str(&format!(
            "- {} {}\n    license: {}\n    source: {}\n    used for: {}\n",
            n.component, n.version, n.license, n.source, n.reason
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_license_matches_the_repository() {
        assert!(APP_LICENSE.starts_with(env!("CARGO_PKG_LICENSE")));
        let license = include_str!("../../LICENSE");
        assert!(license.contains("GNU GENERAL PUBLIC LICENSE"));
        assert!(license.contains("Version 3, 29 June 2007"));
        // Every copyleft component is compatible with the app's own license.
        for n in copyleft_components() {
            assert!(n.license.contains("GPL-3.0"), "{}", n.component);
        }
    }

    #[test]
    fn every_notice_is_complete() {
        for n in NOTICES.iter().chain(MODEL_NOTICES.iter()) {
            assert!(!n.component.is_empty());
            assert!(!n.version.is_empty());
            assert!(
                n.license.contains("MIT")
                    || n.license.contains("Apache")
                    || n.license.contains("GPL")
                    || n.license.contains("Unlicense")
                    || n.license.contains("CC"),
                "{}",
                n.component
            );
            assert!(n.source.starts_with("https://"), "{}", n.component);
            assert!(!n.reason.is_empty());
        }
    }

    #[test]
    fn copyleft_inventory_is_not_empty_and_names_tinyasr() {
        let copyleft = copyleft_components();
        assert!(copyleft.iter().any(|n| n.component == "tinyasr"));
        assert!(
            copyleft
                .iter()
                .any(|n| n.component.starts_with("tinyasr models"))
        );
    }

    #[test]
    fn report_mentions_the_distribution_blocker() {
        let text = report();
        assert!(text.contains("GPL-3.0-or-later"));
        assert!(text.contains("tinyasr"));
    }

    #[test]
    fn vendored_crates_match_the_inventory() {
        // Keep NOTICES in sync with third_party/: every vendored crate must
        // appear in the inventory (drift here is a licensing hazard).
        let mut missing = Vec::new();
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/third_party")).unwrap()
        {
            let name = entry.unwrap().file_name().to_string_lossy().to_string();
            if !NOTICES.iter().any(|n| n.component == name) {
                missing.push(name);
            }
        }
        assert!(
            missing.is_empty(),
            "vendored crates missing from license inventory: {missing:?}"
        );
    }
}
