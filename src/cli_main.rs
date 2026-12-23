//! `sones-cli.exe`: the console executable for tests, diagnostics,
//! benchmarks and scripts (`--version`, `--transcribe`, `--devices`,
//! `eval`, …). Without arguments it runs the desktop app with its log on the
//! console. See [`sones::cli`].

use std::process::ExitCode;

fn main() -> ExitCode {
    sones::cli::main(sones::cli::Frontend::Console)
}
