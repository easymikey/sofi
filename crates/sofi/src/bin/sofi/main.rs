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

/// The top-level help: commands grouped by job, as `gh` groups them.
const HELP: &str = "\
Typed Rust from the Custom Elements Manifest of a web component library.

USAGE
  sofi <command> [flags]

GET A LIBRARY
  init      Ask what to add and how to use it, then add it
  add       Add a library from an npm registry or a folder
  remove    Remove a library and the pins nothing needs any more
  update    Move the pinned versions to the newest the ranges allow
  fetch     Download the pinned packages into the cache

GENERATE
  gen       Write Rust code for each custom-elements.json
  diff      Compare the elements of two manifests

SHIP
  vendor    Copy the JavaScript of the libraries into a directory a server serves

CHECK
  lint      Find unknown custom elements in HTML and maud files

FLAGS
  -h, --help     Show help for a command
  -V, --version  Show the version of sofi

EXAMPLES
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi gen
  $ sofi vendor static/vendor

LEARN MORE
  Run `sofi <command> --help` for the flags and examples of a command.
  Documentation: https://github.com/easymikey/sofi/tree/main/docs
";

#[derive(Debug, Parser)]
#[command(version, about, help_template = HELP)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(
        about = "Write Rust code for each custom-elements.json",
        long_about = "Write Rust code for each custom-elements.json\n\nName the manifests and an output, or name none and generate every entry of [dependencies] in sofi.toml. Files that are already up to date are left alone.",
        after_help = "EXAMPLES
  $ sofi gen
  $ sofi gen custom-elements.json -o src/elements.rs
  $ sofi gen a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check

Exit status: 0 clean, 1 drift under --check, 2 error."
    )]
    Gen(Box<Gen>),
    #[command(
        about = "Ask what to add and how to use it, then add it",
        long_about = "Ask what to add and how to use it, then add it\n\nRuns `sofi add` with your answers. Flags answer their questions; without a terminal every other question takes its default.",
        after_help = "EXAMPLES
  $ sofi init
  $ sofi init @acme/ui-kit --backend maud --output src/ui.rs
  $ sofi init ../ui-kit --build-rs

Exit status: 0 done, 2 error or cancelled."
    )]
    Init(init::Init),
    #[command(
        about = "Compare the elements of two manifests",
        long_about = "Compare the elements of two manifests\n\nElements are compared as the generated Rust sees them. Exits 1 when a change is breaking.",
        after_help = "EXAMPLES
  $ sofi diff old/custom-elements.json new/custom-elements.json
  $ sofi diff old.json new.json --only 'sl-*' --format json

Exit status: 0 no breaking change, 1 breaking change, 2 error."
    )]
    Diff(diff::Diff),
    #[command(
        about = "Find unknown custom elements in HTML and maud files",
        long_about = "Find unknown custom elements in HTML and maud files\n\nChecks HTML files and the maud `html!` blocks of `.rs` files against a manifest. Exits 1 when anything is found.",
        after_help = "EXAMPLES
  $ sofi lint --manifest custom-elements.json templates/*.html
  $ sofi lint --manifest custom-elements.json src/pages.rs --format json

Exit status: 0 no finding, 1 finding, 2 error."
    )]
    Lint(lint::Lint),
    #[command(
        about = "Download the pinned packages into the cache",
        long_about = "Download the pinned packages into the cache\n\n`sofi gen` reads dependency types from this cache and never uses the network. With --manifest, fetches the packages the library's package-lock.json names instead of the [pins] of sofi.toml.",
        after_help = "EXAMPLES
  $ sofi fetch
  $ sofi fetch --manifest ui/custom-elements.json

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error."
    )]
    Fetch(fetch::Fetch),
    #[command(
        about = "Copy the JavaScript of the libraries into a directory a server serves",
        long_about = "Copy the JavaScript of the libraries into a directory a server serves\n\nCopies what the generated import map points at: the built files of the libraries and their dependencies. Run `sofi fetch` first. Files that are already up to date are left alone.",
        after_help = "EXAMPLES
  $ sofi vendor static/vendor
  $ sofi vendor static/vendor --manifest ui/custom-elements.json

Exit status: 0 done, 2 error."
    )]
    Vendor(vendor::Vendor),
    #[command(
        about = "Add a library from an npm registry or a folder",
        long_about = "Add a library from an npm registry or a folder\n\nResolves the package tree, writes the entry to [dependencies] and the [pins] of sofi.toml, and fetches the packages. A library folder is added as a path dependency. Registries and tokens come from .npmrc.",
        after_help = "EXAMPLES
  $ sofi add @acme/ui-kit
  $ sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi add ../ui-kit

A line is printed for each pin that is new (+) or changed (~).
Exit status: 0 done, 2 error."
    )]
    Add(add::Add),
    #[command(
        about = "Remove a library and the pins nothing needs any more",
        long_about = "Remove a library and the pins nothing needs any more\n\nThe generated Rust file is left alone.",
        after_help = "EXAMPLES
  $ sofi remove @acme/ui-kit

A line `- name version` is printed for each pin dropped.
Exit status: 0 done, 2 error."
    )]
    Remove(remove::Remove),
    #[command(
        about = "Move the pinned versions to the newest the ranges allow",
        long_about = "Move the pinned versions to the newest the ranges allow\n\nUpdates the named packages, or every pin when none is named, and fetches them. A range in [dependencies] is never rewritten.",
        after_help = "EXAMPLES
  $ sofi update
  $ sofi update @acme/ui-kit

A line `~ name old -> new` is printed for each pin moved, then the element changes of the dependencies that moved, as `sofi diff` prints them.
Exit status: 0 done, 2 error."
    )]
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
    let message =
        (!matches!(error, dependencies::init::Error::Cancelled)).then(|| error.to_string());
    print_error(message, error.help())
}

/// Prints `error: message` and, when there is one, the `help:` line with the
/// next step.
fn print_error(message: Option<String>, help: Option<String>) -> Outcome {
    let errors = report::errors(message, Format::Text);
    print(&Report {
        stderr: errors.stderr.into_iter().chain(help.map(|help| format!("help: {help}"))).collect(),
        ..errors
    });
    Outcome::Failed
}

/// Prints the error of a command.
fn failed(error: impl std::fmt::Display) -> Outcome {
    print_error(Some(error.to_string()), None)
}

/// Prints the error of a registry command, with its `.npmrc` help.
fn finish(result: Result<(), dependencies::program::Error>) -> Outcome {
    result.map_or_else(
        |error| print_error(Some(error.to_string()), error.help()),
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
