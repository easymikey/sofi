//! `sofi`: Rust types from a Custom Elements Manifest.

use std::{io::Write as _, process::ExitCode};

mod commands;
mod dependencies;
mod error;
mod prompt;
mod render;
mod shell;
mod turn;

use clap::Parser as _;
use commands::{
    generate::{self, Generate, report::Report},
    vendor,
};
use render::Format;
use sofi_core::{Cli, Subcommand};

fn main() -> ExitCode {
    let cli = Cli::parse();
    match &cli.command {
        Subcommand::Generate(args) => generate_command(args, cli.quiet),
        Subcommand::Vendor(args) => {
            exit_code(finish(vendor::run(args, &mut std::io::stdout().lock())))
        }
        Subcommand::Add(_)
        | Subcommand::Diff(_)
        | Subcommand::Fetch(_)
        | Subcommand::Init(_)
        | Subcommand::Remove(_)
        | Subcommand::Update(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_)
        | Subcommand::Lint(_) => exit_code(turn::run(&cli)),
    }
}

/// Prints the error of a command as `render` lays it out.
fn finish(result: Result<(), impl miette::Diagnostic>) -> Outcome {
    result
        .map(|()| Outcome::Clean)
        .unwrap_or_else(|error| render::fail(&mut std::io::stderr().lock(), [error], Format::Text))
}

/// How a command ended; a run of several parts ends as its worst part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Outcome {
    /// Nothing to report.
    Clean,
    /// Drift under `--check`, a breaking change, a lint finding.
    Drift,
    /// An error.
    Failed,
}

/// 0 clean, 1 drift, 2 error.
fn exit_code(outcome: Outcome) -> ExitCode {
    match outcome {
        Outcome::Clean => ExitCode::SUCCESS,
        Outcome::Drift => ExitCode::from(1),
        Outcome::Failed => ExitCode::from(2),
    }
}

/// Runs `sofi gen`.
fn generate_command(args: &Generate, quiet: bool) -> ExitCode {
    let run = generate::run(args, quiet);
    print(&run.report);
    exit_code(run.outcome)
}

/// Prints the report's lines.
fn print(report: &Report) {
    // A closed stream only loses the notes, not the run.
    drop(report.stdout.iter().try_for_each(|line| writeln!(std::io::stdout(), "{line}")));
    drop(report.stderr.iter().try_for_each(|line| writeln!(std::io::stderr(), "{line}")));
}
