//! `sofi`: Rust types from a Custom Elements Manifest.

use std::{io::Write as _, process::ExitCode};

mod commands;
mod dependencies;
mod shell;

use clap::{Parser, Subcommand};
use commands::{
    add, diff, fetch,
    generate::{
        self, Gen,
        report::{self, Format, Report},
    },
    init, lint, remove, update, vendor,
};

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write a Rust module for each custom-elements.json.
    #[command(after_help = "Examples:
  sofi gen custom-elements.json -o src/elements.rs
  sofi gen a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check
  sofi gen          # every [dependencies] entry of sofi.toml

Exit status: 0 clean, 1 drift under --check, 2 error.")]
    Gen(Box<Gen>),
    /// Ask what to add and how the project uses it, then run `sofi add`; flags
    /// answer the questions, and without a terminal the rest takes defaults.
    #[command(after_help = "Examples:
  sofi init
  sofi init @acme/ui-kit --backend maud --output src/ui.rs
  sofi init ../ui-kit --build-rs

Exit status: 0 done, 2 error or cancelled.")]
    Init(init::Init),
    /// Compare the elements of two custom-elements.json files as the
    /// generated Rust sees them; exit 1 when a change is breaking.
    #[command(after_help = "Example:
  sofi diff old/custom-elements.json new/custom-elements.json --only 'sl-*'

Exit status: 0 no breaking change, 1 breaking change, 2 error.")]
    Diff(diff::Diff),
    /// Check custom elements in HTML files and maud `html!` blocks of `.rs`
    /// files against a manifest; exit 1 when anything is found.
    #[command(after_help = "Example:
  sofi lint --manifest custom-elements.json templates/*.html src/pages.rs

Exit status: 0 no finding, 1 finding, 2 error.")]
    Lint(lint::Lint),
    /// Download the packages of `[pins]` into the cache `sofi gen` reads
    /// dependency types from (with `--manifest`, those the library's
    /// package-lock.json names); `sofi gen` itself never uses the network.
    #[command(after_help = "Examples:
  sofi fetch --manifest ui/custom-elements.json
  sofi fetch        # every pin of sofi.toml

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error.")]
    Fetch(fetch::Fetch),
    /// Copy the JavaScript the generated import map points at, the library's
    /// built files and its dependencies from the cache, into a directory the
    /// web server serves (`sofi fetch` first).
    #[command(after_help = "Examples:
  sofi vendor static/vendor --manifest ui/custom-elements.json
  sofi vendor static/vendor        # the path libraries and pins of sofi.toml

Files that are already up to date are left alone.
Exit status: 0 done, 2 error.")]
    Vendor(vendor::Vendor),
    /// Add a library from an npm registry to `sofi.toml`: resolve its tree,
    /// write the entry and the `[pins]`, and fetch the packages; a library
    /// directory is added as a path dependency.
    #[command(after_help = "Examples:
  sofi add @acme/ui-kit
  sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  sofi add @acme/ui-kit --registry https://npm.acme.dev/
  sofi add ../ui-kit

A pin line is printed for each package that is new (+) or changed (~).
Registries and tokens come from .npmrc.
Exit status: 0 done, 2 error.")]
    Add(add::Add),
    /// Remove a library from `sofi.toml` and the `[pins]` nothing needs any
    /// more; the generated file is left alone.
    #[command(after_help = "Examples:
  sofi remove @acme/ui-kit

A line `- name version` is printed for each pin dropped.
Exit status: 0 done, 2 error.")]
    Remove(remove::Remove),
    /// Move the `[pins]` to the newest versions the ranges of `[dependencies]`
    /// allow, for the named packages (all without a name), and fetch them; a
    /// range is never rewritten.
    #[command(after_help = "Examples:
  sofi update
  sofi update @acme/ui-kit

A line `~ name old -> new` is printed for each pin moved, then the element
changes of the dependencies that moved, as `sofi diff` prints them.
Exit status: 0 done, 2 error.")]
    Update(update::Update),
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Gen(args) => gen_command(&args),
        Command::Init(args) => exit_code(
            init::run(&args, &mut std::io::stdout().lock())
                .map_or_else(|error| init_failed(&error), |()| Outcome::Clean),
        ),
        Command::Diff(args) => exit_code(diff::diff(&args, &mut std::io::stderr().lock())),
        Command::Lint(args) => exit_code(lint::lint(&args, &mut std::io::stderr().lock())),
        Command::Vendor(args) => exit_code(
            vendor::run(&args, &mut std::io::stdout().lock())
                .map_or_else(failed, |()| Outcome::Clean),
        ),
        Command::Add(args) => exit_code(finish(add::add(&args, &mut std::io::stdout().lock()))),
        Command::Remove(args) => {
            exit_code(finish(remove::remove(&args, &mut std::io::stdout().lock())))
        }
        Command::Update(args) => {
            exit_code(finish(update::update(&args, &mut std::io::stdout().lock())))
        }
        Command::Fetch(args) => exit_code(
            fetch::fetch(&args, &mut std::io::stdout().lock())
                .map_or_else(failed, |()| Outcome::Clean),
        ),
    }
}

/// Prints the error of `sofi init` with its help; a cancel prints only the help.
fn init_failed(error: &dependencies::init::Error) -> Outcome {
    print(&report::errors(
        std::iter::once(error.to_string())
            .filter(|_| !matches!(error, dependencies::init::Error::Cancelled))
            .chain(error.help().map(|help| format!("help: {help}"))),
        Format::Text,
    ));
    Outcome::Failed
}

/// Prints the error of a command.
fn failed(error: impl std::fmt::Display) -> Outcome {
    print(&report::errors([error.to_string()], Format::Text));
    Outcome::Failed
}

/// Prints the error of a registry command, with its `.npmrc` help.
fn finish(result: Result<(), dependencies::program::Error>) -> Outcome {
    result.map_or_else(
        |error| {
            print(&report::errors(
                std::iter::once(error.to_string())
                    .chain(error.help().map(|help| format!("help: {help}"))),
                Format::Text,
            ));
            Outcome::Failed
        },
        |()| Outcome::Clean,
    )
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
fn gen_command(args: &Gen) -> ExitCode {
    let run = generate::run(args);
    print(&run.report);
    exit_code(run.outcome)
}

/// Prints the report's lines.
fn print(report: &Report) {
    // A closed stream only loses the notes, not the run.
    drop(report.stdout.iter().try_for_each(|line| writeln!(std::io::stdout(), "{line}")));
    drop(report.stderr.iter().try_for_each(|line| writeln!(std::io::stderr(), "{line}")));
}
