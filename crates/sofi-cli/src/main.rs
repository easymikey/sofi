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
use commands::generate::{self, Generate, report::Report};
use sofi_core::{Cli, Subcommand};

fn main() -> ExitCode {
    let cli = Cli::parse();
    match &cli.command {
        Subcommand::Generate(args) if args.runs_in_core() => ExitCode::from(turn::run(&cli)),
        Subcommand::Generate(args) => generate_command(args, cli.quiet),
        Subcommand::Add(_)
        | Subcommand::Diff(_)
        | Subcommand::Fetch(_)
        | Subcommand::Init(_)
        | Subcommand::Remove(_)
        | Subcommand::Update(_)
        | Subcommand::Vendor(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_)
        | Subcommand::Lint(_) => ExitCode::from(turn::run(&cli)),
    }
}

/// Runs `sofi gen`.
fn generate_command(args: &Generate, quiet: bool) -> ExitCode {
    let run = generate::run(args, quiet);
    print(&run.report);
    ExitCode::from(run.status)
}

/// Prints the report's lines.
fn print(report: &Report) {
    // A closed stream only loses the notes, not the run.
    drop(report.stdout.iter().try_for_each(|line| writeln!(std::io::stdout(), "{line}")));
    drop(report.stderr.iter().try_for_each(|line| writeln!(std::io::stderr(), "{line}")));
}
