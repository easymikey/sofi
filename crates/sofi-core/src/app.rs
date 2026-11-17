//! Where a plan is run: `execute` opens the one project, plans a command over
//! the answers the shell has brought, and says what the shell does next.
//!
//! The entry of a run is the clap [`Cli`]: its [`Subcommand`] names every
//! command, and [`execute`] plans the ones that have a plan. The others are
//! their flags only, until the binary stops running them itself.

// The flags of the commands the binary still runs itself: it names them here.
pub use crate::command::{
    add::{Add, Spec},
    audit::Audit,
    diff::Diff,
    fetch::Fetch,
    generate::Generate,
    init::Init,
    lint::Lint,
    outdated::Outdated,
    pins::Pins,
    prune::Prune,
    remove::Remove,
    update::Update,
    vendor::Vendor,
    why::Why,
};
use crate::{
    command::Command,
    error,
    event::{Event, Verbosity},
    exchange::{Request, Responses},
    plan::Plan,
    report::{Format, Report},
};

/// The top-level help: commands grouped by job, as `gh` groups them.
const HELP: &str = "\
Typed Rust from the Custom Elements Manifest of a web component library.

USAGE
  sofi <command> [flags]

GET A LIBRARY
  init      Ask what to add and how to use it, then add it
  add       Add a library from an npm registry or a folder
  remove    Remove a library and the pins nothing requests any more
  update    Move the pinned versions to the newest the ranges allow
  fetch     Download the pinned packages into the cache
  why       Show which entries pull a package in
  pins      List the pinned versions of the config
  prune     Drop the pins no entry needs any more

GENERATE
  gen       Write Rust code for each custom-elements.json
  diff      Compare the elements of two manifests

SHIP
  vendor    Copy the JavaScript of the libraries into a directory a server serves

CHECK
  lint      Find unknown custom elements in HTML and maud files
  outdated  Show where each pin stands against the newest version
  audit     Show the advisories of the pinned packages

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

/// The command line, parsed.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_core::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "-q", "remove", "@acme/ui-kit"])?;
/// assert!(cli.quiet && !cli.verbose);
/// assert!(matches!(cli.command, Subcommand::Remove(_)));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, clap::Parser)]
#[command(
    name = "sofi",
    version,
    about = "Typed Rust from the Custom Elements Manifest of a web component library.",
    help_template = HELP
)]
pub struct Cli {
    /// Print warnings and results only
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Print every file read and every request made
    #[arg(short, long, global = true)]
    pub verbose: bool,
    /// What to do.
    #[command(subcommand)]
    pub command: Subcommand,
}

/// Every command of sofi.
#[derive(Debug, Clone, clap::Subcommand)]
pub enum Subcommand {
    /// `sofi gen`.
    #[command(
        name = "gen",
        about = "Write Rust code for each custom-elements.json",
        long_about = "Write Rust code for each custom-elements.json\n\nName the manifests and an output, or name none and generate every entry of [dependencies] in sofi.toml. Files that are already up to date are left alone.",
        after_help = "EXAMPLES
  $ sofi gen
  $ sofi gen custom-elements.json -o src/elements.rs
  $ sofi gen a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check

Exit status: 0 clean, 1 drift under --check, 2 error."
    )]
    Generate(Box<Generate>),
    /// `sofi init`.
    #[command(
        about = "Ask what to add and how to use it, then add it",
        long_about = "Ask what to add and how to use it, then add it\n\nRuns `sofi add` with your answers. Flags answer their questions; without a terminal every other question takes its default.",
        after_help = "EXAMPLES
  $ sofi init
  $ sofi init @acme/ui-kit --backend maud --output src/ui.rs
  $ sofi init ../ui-kit --build-rs

Exit status: 0 done, 2 error or cancelled."
    )]
    Init(Init),
    /// `sofi diff`.
    #[command(
        about = "Compare the elements of two manifests",
        long_about = "Compare the elements of two manifests\n\nElements are compared as the generated Rust sees them. Exits 1 when a change is major.",
        after_help = "EXAMPLES
  $ sofi diff old/custom-elements.json new/custom-elements.json
  $ sofi diff old.json new.json --only 'sl-*' --format json

Exit status: 0 no major change, 1 major change, 2 error."
    )]
    Diff(Diff),
    /// `sofi lint`.
    #[command(
        about = "Find unknown custom elements in HTML and maud files",
        long_about = "Find unknown custom elements in HTML and maud files\n\nChecks HTML files and the maud `html!` blocks of `.rs` files against a manifest. Exits 1 when anything is found.",
        after_help = "EXAMPLES
  $ sofi lint --manifest custom-elements.json templates/*.html
  $ sofi lint --manifest custom-elements.json src/pages.rs --format json

Exit status: 0 no error, 1 error, 2 error."
    )]
    Lint(Lint),
    /// `sofi fetch`.
    #[command(
        about = "Download the pinned packages into the cache",
        long_about = "Download the pinned packages into the cache\n\n`sofi gen` reads dependency types from this cache and never uses the network. With --manifest, fetches the packages the library's package.json asks for, resolved like a registry library's, instead of the [pins] of sofi.toml.",
        after_help = "EXAMPLES
  $ sofi fetch
  $ sofi fetch --manifest ui/custom-elements.json

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error."
    )]
    Fetch(Fetch),
    /// `sofi vendor`.
    #[command(
        about = "Copy the JavaScript of the libraries into a directory a server serves",
        long_about = "Copy the JavaScript of the libraries into a directory a server serves\n\nCopies what the generated import map points at: the built files of the libraries and their dependencies. Run `sofi fetch` first. Files that are already up to date are left alone.",
        after_help = "EXAMPLES
  $ sofi vendor static/vendor
  $ sofi vendor static/vendor --manifest ui/custom-elements.json

Exit status: 0 done, 2 error."
    )]
    Vendor(Vendor),
    /// `sofi add`.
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
    Add(Add),
    /// `sofi remove`.
    #[command(
        about = "Remove a library and the pins nothing needs any more",
        long_about = "Remove a library and the pins nothing needs any more\n\nThe generated Rust file is left alone.",
        after_help = "EXAMPLES
  $ sofi remove @acme/ui-kit

A line `- name version` is printed for each pin dropped.
Exit status: 0 done, 2 error."
    )]
    Remove(Remove),
    /// `sofi update`.
    #[command(
        about = "Move the pinned versions to the newest the ranges allow",
        long_about = "Move the pinned versions to the newest the ranges allow\n\nUpdates the named packages, or every pin when none is named, and fetches them. A range in [dependencies] is never rewritten.",
        after_help = "EXAMPLES
  $ sofi update
  $ sofi update @acme/ui-kit

A line `~ name old -> new` is printed for each pin moved, then the element changes of the dependencies that moved, as `sofi diff` prints them.
Exit status: 0 done, 2 error."
    )]
    Update(Update),
    /// `sofi why`.
    #[command(
        about = "Show which entries pull a package in",
        long_about = "Show which entries pull a package in\n\nPrints a chain from each entry of [dependencies] that reaches the package, the entry first. Reads the registries for the packages' own dependencies.",
        after_help = "EXAMPLES
  $ sofi why lit
  $ sofi why @acme/icons --format json

Each entry that pulls the package in prints one line `entry > package > ...`.
Exit status: 0 done, 2 error, also when no entry requests the package."
    )]
    Why(Why),
    /// `sofi outdated`.
    #[command(
        about = "Show where each pin stands against the newest version",
        long_about = "Show where each pin stands against the newest version\n\nTells, for each registry entry of [dependencies], its pin and the newest version its registry offers: the `latest` tag, else the highest version. A range in sofi.toml does not limit it. Nothing is written.",
        after_help = "EXAMPLES
  $ sofi outdated
  $ sofi outdated --format json

A line `name pinned -> newest` is printed for each entry that is behind, `name pinned up to date` for the others.
Exit status: 0 done, 2 error."
    )]
    Outdated(Outdated),
    /// `sofi pins`.
    #[command(
        about = "List the pinned versions of the config",
        long_about = "List the pinned versions of the config\n\nReads sofi.toml alone: nothing is fetched and nothing is written.",
        after_help = "EXAMPLES
  $ sofi pins
  $ sofi pins --format json

Each pin prints one line `name version`, sorted by name.
Exit status: 0 done, 2 error."
    )]
    Pins(Pins),
    /// `sofi audit`.
    #[command(
        about = "Show the advisories of the pinned packages",
        long_about = "Show the advisories of the pinned packages\n\nAsks the registry of each package in the resolved tree what it warns of the pinned version. Nothing is written.",
        after_help = "EXAMPLES
  $ sofi audit
  $ sofi audit --format json

Each advisory prints one line `name version: id title`.
Exit status: 0 no advisory, 1 advisory, 2 error."
    )]
    Audit(Audit),
    /// `sofi prune`.
    #[command(
        about = "Drop the pins no entry needs any more",
        long_about = "Drop the pins no entry needs any more\n\nResolves the entries of [dependencies] and removes from [pins] every package the search did not pick. A pin that stays is not changed.",
        after_help = "EXAMPLES
  $ sofi prune
  $ sofi prune --dry-run

A line `- name version` is printed for each pin dropped.
Exit status: 0 done, 2 error, also when every pin is needed."
    )]
    Prune(Prune),
}

/// The token that opens a project: only this module makes one, so no other
/// file of the crate plans a second project.
#[derive(Debug)]
pub struct Opening(());

impl Opening {
    /// The token, for [`execute`] alone.
    const fn new() -> Self {
        Self(())
    }
}

/// How one pass of a plan over the answers so far ended.
#[derive(Debug)]
pub enum Round {
    /// The plan stopped at something the shell has to bring.
    Requests {
        /// What to bring.
        request: Request,
        /// What the plan told so far.
        events: Vec<Event>,
    },
    /// The plan is over.
    Done {
        /// What to do and say, or why it failed.
        result: Result<Report, Box<error::Error>>,
        /// The format of the command.
        format: Format,
        /// What the plan told.
        events: Vec<Event>,
    },
}

/// Plans the command line over `answers`: what the plan stopped at, or its
/// end. `None` for a command that has no plan yet, which the binary runs
/// itself.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_core::{Responses, Cli, Request, Round, execute};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "remove", "kit"])?;
/// let round = execute(cli, &Responses::default());
/// assert!(matches!(round, Some(Round::Requests { request: Request::Read(_), .. })));
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn execute(Cli { quiet, verbose, command }: Cli, responses: &Responses) -> Option<Round> {
    let verbosity = Verbosity::from((quiet, verbose));
    match command {
        Subcommand::Add(add) => Some(run(add, responses, verbosity)),
        Subcommand::Remove(remove) => Some(run(remove, responses, verbosity)),
        Subcommand::Update(update) => Some(run(update, responses, verbosity)),
        Subcommand::Why(why) => Some(run(why, responses, verbosity)),
        Subcommand::Outdated(outdated) => Some(run(outdated, responses, verbosity)),
        Subcommand::Pins(pins) => Some(run(pins, responses, verbosity)),
        Subcommand::Audit(audit) => Some(run(audit, responses, verbosity)),
        Subcommand::Prune(prune) => Some(run(prune, responses, verbosity)),
        Subcommand::Lint(lint) => Some(run(lint, responses, verbosity)),
        Subcommand::Diff(diff) => Some(run(diff, responses, verbosity)),
        Subcommand::Fetch(fetch) => Some(run(fetch, responses, verbosity)),
        Subcommand::Init(init) => Some(run(init, responses, verbosity)),
        Subcommand::Generate(generate) => generate
            .runs_in_core()
            .then(|| run(Generate { quiet, ..*generate }, responses, verbosity)),
        Subcommand::Vendor(vendor) => Some(run(vendor, responses, verbosity)),
    }
}

/// Plans `command` over `answers`, telling what `verbosity` shows.
pub(crate) fn run<C: Command>(command: C, responses: &Responses, verbosity: Verbosity) -> Round {
    Plan::open(responses, verbosity, &Opening::new()).plan(command)
}

/// The report of a round that is over and did not fail.
#[cfg(test)]
pub(crate) fn reported(round: Round) -> Option<Report> {
    match round {
        Round::Done { result, .. } => result.ok(),
        Round::Requests { .. } => None,
    }
}

/// The error of a round that failed.
#[cfg(test)]
pub(crate) fn failed(round: Round) -> Option<error::Error> {
    match round {
        Round::Done { result, .. } => result.err().map(|error| *error),
        Round::Requests { .. } => None,
    }
}

/// What a round that stopped asks for, and how many events it told.
#[cfg(test)]
pub(crate) fn requested(round: Round) -> Option<(Request, usize)> {
    match round {
        Round::Requests { request, events } => Some((request, events.len())),
        Round::Done { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::*;

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    #[test]
    fn the_command_line_has_no_flag_twice() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_command_without_a_plan_is_left_to_the_caller() -> Fallible {
        let cli =
            Cli::try_parse_from(["sofi", "gen", "--output", "out.rs", "custom-elements.json"])?;
        assert!(execute(cli, &Responses::default()).is_none());
        Ok(())
    }

    #[test]
    fn the_global_flags_come_before_or_after_the_command() -> Fallible {
        let before = Cli::try_parse_from(["sofi", "-v", "remove", "kit"])?;
        let after = Cli::try_parse_from(["sofi", "remove", "kit", "-v"])?;
        assert!(before.verbose && after.verbose);
        let both = Cli::try_parse_from(["sofi", "-q", "-v", "remove", "kit"]);
        assert_eq!(
            both.err().map(|error| error.kind()),
            Some(clap::error::ErrorKind::ArgumentConflict)
        );
        Ok(())
    }

    /// How many events the first round of `sofi <flag> remove kit` told.
    fn told(flag: &str) -> Result<usize, Box<dyn core::error::Error>> {
        let cli = Cli::try_parse_from(["sofi", flag, "remove", "kit"])?;
        let round = execute(cli, &Responses::default()).ok_or("no plan")?;
        Ok(requested(round).map(|(_, told)| told).unwrap_or(0))
    }

    #[test]
    fn the_quiet_run_tells_less_than_the_verbose_one() -> Fallible {
        assert_eq!((told("-q")?, told("-v")?), (0, 1));
        Ok(())
    }
}
