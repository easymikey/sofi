//! Entry points for parsing the command line and updating an existing parse.

use core::sync::atomic::{AtomicU8, Ordering};
use std::ffi::{OsStr, OsString};
use std::sync::Arc;

use clap::{
    Arg, Args as _, Command, CommandFactory, Error, FromArgMatches as _, Parser,
    builder::{BoolValueParser, PossibleValue, TypedValueParser},
    error::{ContextKind, ContextValue, ErrorKind},
    parser::ValueSource,
};

use crate::cli::{Cli, Subcommand};

/// Builds a fresh command tree for `sofi`, including global `--color` and `explain`.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), clap::Error> {
/// let matches = sofi_cli::cli::binary_command()
///     .try_get_matches_from(["sofi", "explain", "--list", "--color", "never"])?;
/// assert_eq!(matches.subcommand_name(), Some("explain"));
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
            .value_parser(crate::cli::args::format_parser()).default_value("text").help("Output format"));
    let color = Arg::new("color")
        .long("color")
        .global(true)
        .value_name("WHEN")
        .value_parser(GlobalOption {
            parser: clap::value_parser!(clap::ColorChoice),
            seen: Arc::default(),
            id: COLOR,
        })
        .default_value("auto")
        .help("Control color in human-readable output on stderr")
        .long_help(
            "Control color in human-readable output on stderr. In `auto` mode, use color only on \
             a terminal when `CI` and `NO_COLOR` are unset and `TERM` is not `dumb`. Use `always` \
             to override these checks. JSON output never uses color.",
        );
    // mut_arg moves quiet and verbose to the end. Add color first so help,
    // completion and the generated reference retain the binary's option order.
    check_global_flags(Cli::augment_args(Command::new("sofi")).arg(color).subcommand(explain))
}

impl CommandFactory for Cli {
    fn command() -> Command {
        check_global_flags(Self::augment_args(Command::new("sofi")))
    }

    fn command_for_update() -> Command {
        check_global_flags(Self::augment_args_for_update(Command::new("sofi")))
    }
}

impl Parser for Cli {
    fn try_update_from<I, T>(&mut self, itr: I) -> Result<(), Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        try_update_cli(self, itr)
    }

    fn update_from<I, T>(&mut self, itr: I)
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        // Preserve the exiting variant of clap's Parser contract.
        self.try_update_from(itr).unwrap_or_else(|error| error.exit());
    }
}

fn try_update_cli<I, T>(cli: &mut Cli, itr: I) -> Result<(), Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let mut matches = Cli::command_for_update().try_get_matches_from(itr)?;
    let explicit_config = matches
        .subcommand()
        .map(|(_, args)| args)
        .filter(|args| args.try_contains_id("config").unwrap_or(false))
        .and_then(|args| args.value_source("config"))
        == Some(ValueSource::CommandLine);
    let config_arg = if explicit_config { ConfigArg::Explicit } else { ConfigArg::Default };
    // Clap checks only the incoming arguments. Commit a merge only after checking retained flags.
    let mut next = cli.clone();
    next.update_from_arg_matches_mut(&mut matches)?;
    validate_update(&next, config_arg)?;
    *cli = next;
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ConfigArg {
    #[default]
    Default,
    Explicit,
}

fn validate_update(cli: &Cli, config: ConfigArg) -> Result<(), Error> {
    let Some((first, second)) = update_conflict(cli, config) else { return Ok(()) };
    Err(Cli::command().error(
        ErrorKind::ArgumentConflict,
        format!("the argument '{first}' cannot be used with '{second}'"),
    ))
}

fn update_conflict(cli: &Cli, config: ConfigArg) -> Option<(&'static str, &'static str)> {
    let configured = |path: &std::path::Path| {
        config == ConfigArg::Explicit || path != std::path::Path::new("sofi.toml")
    };
    if cli.quiet && cli.verbose {
        return Some(("--quiet", "--verbose"));
    }
    if let Subcommand::Init(args) = &cli.command
        && args.build_rs
        && args.output.is_some()
    {
        return Some(("--output", "--build-rs"));
    }
    if let Subcommand::Man(args) = &cli.command
        && args.dir.is_some()
        && args.command.is_some()
    {
        return Some(("--dir", "<COMMAND>"));
    }
    if let Subcommand::Lint(args) = &cli.command
        && args.manifest.is_some()
        && configured(&args.config)
    {
        return Some(("--manifest", "--config"));
    }
    let Subcommand::Generate(args) = &cli.command else { return None };
    if !args.manifests.is_empty() && configured(&args.config) {
        return Some(("--manifest", "--config"));
    }
    if args.check && args.vscode_data.is_some() {
        return Some(("--check", "--vscode-data"));
    }
    if args.check && args.css_data.is_some() {
        return Some(("--check", "--css-data"));
    }
    None
}

const QUIET: u8 = 1;
const VERBOSE: u8 = 2;
const COLOR: u8 = 3;

fn check_global_flags(command: Command) -> Command {
    let seen = Arc::new(AtomicU8::default());
    [("quiet", QUIET), ("verbose", VERBOSE)].into_iter().fold(command, |command, (name, id)| {
        let parser = GlobalOption { parser: BoolValueParser::new(), seen: Arc::clone(&seen), id };
        command.mut_arg(name, |arg| arg.value_parser(parser))
    })
}

// Clap validates each subcommand before merging global options. Track explicit
// values across all depths of one parse; defaults do not count as occurrences.
#[derive(Clone)]
struct GlobalOption<P> {
    parser: P,
    seen: Arc<AtomicU8>,
    id: u8,
}

impl<P: TypedValueParser> TypedValueParser for GlobalOption<P> {
    type Value = P::Value;

    fn parse_ref(
        &self,
        cmd: &Command,
        arg: Option<&Arg>,
        value: &OsStr,
    ) -> Result<Self::Value, Error> {
        self.parse_ref_(cmd, arg, value, ValueSource::CommandLine)
    }

    fn parse_ref_(
        &self,
        cmd: &Command,
        arg: Option<&Arg>,
        value: &OsStr,
        source: ValueSource,
    ) -> Result<Self::Value, Error> {
        let parsed = self.parser.parse_ref_(cmd, arg, value, source)?;
        check_occurrence(cmd, arg, source, self)?;
        Ok(parsed)
    }

    fn parse_(
        &self,
        cmd: &Command,
        arg: Option<&Arg>,
        value: OsString,
        source: ValueSource,
    ) -> Result<Self::Value, Error> {
        self.parse_ref_(cmd, arg, &value, source)
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        self.parser.possible_values()
    }
}

fn check_occurrence(
    cmd: &Command,
    arg: Option<&Arg>,
    source: ValueSource,
    option: &GlobalOption<impl TypedValueParser>,
) -> Result<(), Error> {
    let Some(arg) = arg.filter(|_| source == ValueSource::CommandLine) else { return Ok(()) };
    let first = option.seen.swap(option.id, Ordering::Relaxed);
    if first == 0 {
        return Ok(());
    }

    let first = match first {
        QUIET => "--quiet".to_owned(),
        VERBOSE => "--verbose".to_owned(),
        _ => arg.to_string(),
    };
    let mut error = Error::new(ErrorKind::ArgumentConflict).with_cmd(cmd);
    error.insert(ContextKind::InvalidArg, ContextValue::String(first));
    error.insert(ContextKind::PriorArg, ContextValue::String(arg.to_string()));
    error.insert(ContextKind::Usage, ContextValue::StyledStr(cmd.clone().render_usage()));
    Err(error)
}
