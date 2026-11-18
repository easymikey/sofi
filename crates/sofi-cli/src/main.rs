//! `sofi`: Rust types from a Custom Elements Manifest.

use std::{io::Write as _, process::ExitCode};

mod commands;
mod dependencies;
mod error;
mod render;
mod shell;
mod turn;

use clap::Parser as _;
use commands::{
    completions,
    generate::{self, Generate, report::Report},
    man,
};
use sofi_core::{Cli, Subcommand};

fn main() -> ExitCode {
    let cli = Cli::parse();
    match &cli.command {
        Subcommand::Generate(args) if args.runs_in_core() => ExitCode::from(turn::run(&cli)),
        Subcommand::Generate(args) => generate_command(args, cli.quiet),
        Subcommand::Completions(args) => write_out(Ok(completions::script(args.shell))),
        Subcommand::Man(args) => write_out(man::page(args.command.as_deref())),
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

/// Writes a generated page to stdout, or prints why there is none.
fn write_out(page: Result<Vec<u8>, clap::Error>) -> ExitCode {
    match page {
        Ok(bytes) => {
            // A closed stream only loses the page, not the run.
            drop(std::io::stdout().write_all(&bytes));
            ExitCode::SUCCESS
        }
        Err(error) => {
            drop(error.print());
            ExitCode::from(2)
        }
    }
}

/// Prints the report's lines.
fn print(report: &Report) {
    // A closed stream only loses the notes, not the run.
    drop(report.stdout.iter().try_for_each(|line| writeln!(std::io::stdout(), "{line}")));
    drop(report.stderr.iter().try_for_each(|line| writeln!(std::io::stderr(), "{line}")));
}
