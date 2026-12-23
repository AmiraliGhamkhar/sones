//! `sones.exe`: the desktop app.
//!
//! Release builds use the Windows GUI subsystem, so starting the app opens
//! no console window; debug builds keep the console for development. The
//! same command-line options are available in the console executable
//! `sones-cli.exe` ([`sones::cli`]).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    sones::cli::main(sones::cli::Frontend::Desktop)
}
