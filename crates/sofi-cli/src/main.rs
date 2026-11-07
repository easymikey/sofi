//! `sofi`: Rust types from a Custom Elements Manifest.

use std::{io::Write as _, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use sofi_core::Error;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write the Rust module for a custom-elements.json.
    Gen {
        /// Path to custom-elements.json.
        manifest: PathBuf,
        /// Output Rust file.
        #[arg(short, long)]
        output: PathBuf,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut stderr = std::io::stderr().lock();
            // Nothing is left to report to if stderr is closed.
            if writeln!(stderr, "sofi: {error}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), Error> {
    let Command::Gen { manifest, output } = cli.command;
    let json = std::fs::read_to_string(&manifest).map_err(|source| Error::Read {
        path: manifest.clone(),
        source,
    })?;
    let code = sofi_core::generate(&json, &manifest.display().to_string())?;
    std::fs::write(&output, code).map_err(|source| Error::Write {
        path: output,
        source,
    })
}
