//! Entry points for parsing the command line and updating an existing parse.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::ffi::{OsStr, OsString};

use clap::{
    Arg, Args as _, Command, CommandFactory, Error, FromArgMatches as _, Parser,
    builder::{BoolValueParser, TypedValueParser},
    error::{ContextKind, ContextValue, ErrorKind},
};

use crate::{cli::Cli, report::Format};

/// Builds the binary's command tree, including `--color` and `explain` outside [`Cli`].
///
/// Build a fresh tree for each parse: global flag checks track occurrences
/// across subcommands. Use [`Cli`] directly for calls to [`crate::cli::execute`].
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), clap::Error> {
/// let matches = sofi_core::cli::binary_command()
///     .try_get_matches_from(["sofi", "explain", "--list", "--color", "never"])?;
/// assert_eq!(matches.subcommand_name(), Some("explain"));
/// assert_eq!(matches.get_one("color"), Some(&clap::ColorChoice::Never));
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn binary_command() -> Command {
    let explain = Command::new("explain")
        .display_order(16)
        .about("Explain a diagnostic code or list all codes")
        .long_about("Explain a diagnostic code or list all codes\n\n\
            Read the built-in catalog without loading project files or using the network. A code is case sensitive. Each explanation includes a fix, incorrect and corrected examples, and related codes. With --format json, print one object per line.")
        .after_help("Examples:
  $ sofi explain SOFI0001
  $ sofi explain --list
  $ sofi explain SOFI0002 --format json

Exit status: 0 done, 2 unknown code or invalid arguments.")
        .arg(Arg::new("code").value_name("CODE").help("Diagnostic code, for example SOFI0001"))
        .arg(Arg::new("list").long("list").action(clap::ArgAction::SetTrue).help("List codes and titles"))
        .group(clap::ArgGroup::new("query").args(["code", "list"]).required(true))
        .arg(Arg::new("format").long("format").value_name("FORMAT")
            .value_parser(clap::value_parser!(Format)).default_value("text").help("Output format"));
    let color = Arg::new("color")
        .long("color")
        .global(true)
        .value_name("WHEN")
        .value_parser(clap::value_parser!(clap::ColorChoice))
        .default_value("auto")
        .help("Control color in human-readable output on stderr")
        .long_help(
            "Control color in human-readable output on stderr. In `auto` mode, use color only on \
             a terminal when `CI` and `NO_COLOR` are unset and `TERM` is not `dumb`. Use `always` \
             to override these checks. JSON output never uses color.",
        );
    check_global_flags(Cli::command().arg(color).subcommand(explain))
}

impl CommandFactory for Cli {
    fn command() -> Command {
        Self::augment_args(Command::new("sofi"))
    }

    fn command_for_update() -> Command {
        Self::augment_args_for_update(Command::new("sofi"))
    }
}

impl Parser for Cli {
    fn parse() -> Self {
        Self::try_parse().unwrap_or_else(|error| error.exit())
    }

    fn try_parse() -> Result<Self, Error> {
        let command = check_global_flags(Self::command());
        Self::from_arg_matches_mut(&mut command.try_get_matches()?)
            .map_err(|error| error.format(&mut Self::command()))
    }

    fn parse_from<I, T>(itr: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        Self::try_parse_from(itr).unwrap_or_else(|error| error.exit())
    }

    fn try_parse_from<I, T>(itr: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let command = check_global_flags(Self::command());
        Self::from_arg_matches_mut(&mut command.try_get_matches_from(itr)?)
            .map_err(|error| error.format(&mut Self::command()))
    }

    fn update_from<I, T>(&mut self, itr: I)
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        self.try_update_from(itr).unwrap_or_else(|error| error.exit());
    }

    fn try_update_from<I, T>(&mut self, itr: I) -> Result<(), Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let command = check_global_flags(Self::command_for_update());
        self.update_from_arg_matches_mut(&mut command.try_get_matches_from(itr)?)
            .map_err(|error| error.format(&mut Self::command_for_update()))
    }
}

const QUIET: u8 = 1;
const VERBOSE: u8 = 2;

fn check_global_flags(command: Command) -> Command {
    let seen = Arc::new(Occurrences::default());
    [("quiet", QUIET), ("verbose", VERBOSE)].into_iter().fold(command, |command, (id, bit)| {
        command.mut_arg(id, |arg| arg.value_parser(GlobalFlag { seen: Arc::clone(&seen), bit }))
    })
}

// Clap validates the root and subcommand independently before merging their global flags.
#[derive(Default)]
struct Occurrences {
    root: AtomicU8,
    subcommand: AtomicBool,
}

#[derive(Clone)]
struct GlobalFlag {
    seen: Arc<Occurrences>,
    bit: u8,
}

impl TypedValueParser for GlobalFlag {
    type Value = bool;

    fn parse_ref(&self, cmd: &Command, arg: Option<&Arg>, value: &OsStr) -> Result<bool, Error> {
        let enabled = BoolValueParser::new().parse_ref(cmd, arg, value)?;
        check_occurrence(self, cmd, arg, enabled)
    }
}

fn check_occurrence(
    flag: &GlobalFlag,
    cmd: &Command,
    arg: Option<&Arg>,
    enabled: bool,
) -> Result<bool, Error> {
    if cmd.get_name() == "sofi" && enabled {
        flag.seen.root.fetch_or(flag.bit, Ordering::Relaxed);
    }
    if cmd.get_name() == "sofi" {
        return Ok(enabled);
    }
    if enabled {
        flag.seen.subcommand.store(true, Ordering::Relaxed);
    }
    let Some(arg) = arg else { return Ok(enabled) };
    if flag.seen.root.load(Ordering::Relaxed) != flag.bit
        || !flag.seen.subcommand.load(Ordering::Relaxed)
    {
        return Ok(enabled);
    }

    // Defaults run after help and before required-argument checks, like clap's conflicts.
    let prior = match (enabled, flag.bit) {
        (true, _) => arg.to_string(),
        (false, QUIET) => "--verbose".to_owned(),
        (false, _) => "--quiet".to_owned(),
    };
    let mut error = Error::new(ErrorKind::ArgumentConflict).with_cmd(cmd); // mut: clap adds error context in place
    error.insert(ContextKind::InvalidArg, ContextValue::String(arg.to_string()));
    error.insert(ContextKind::PriorArg, ContextValue::String(prior));
    error.insert(ContextKind::Usage, ContextValue::StyledStr(cmd.clone().render_usage()));
    Err(error)
}
