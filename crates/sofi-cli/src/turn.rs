//! The loop of a command that has a plan in `sofi_core`: plan over the
//! answers so far, bring what the plan stopped at, plan again, and at the end
//! write what the report asks and say what it says.

use std::{
    collections::BTreeMap,
    io::{ErrorKind, Write as _},
    path::PathBuf,
};

use sofi::Cache;
use sofi_core::{
    Cli, Request, Responses, Round, Subcommand, ask,
    error::Error,
    event::{Event, Verbosity},
    execute,
    file::{self, Cause, Dir},
    report::{Format, Report, Verdict},
};

use crate::{Outcome, prompt, render, shell};

/// The error of a world that cannot do it yet.
const UNSUPPORTED: Cause = Cause(ErrorKind::Unsupported);

/// Runs `cli` to its end.
pub(crate) fn run(cli: &Cli) -> Outcome {
    turn(cli, cache_of(cli).as_ref(), Responses::default(), 0)
}

/// The cache the command fills: the one `--cache` names, else the user's.
fn cache_of(cli: &Cli) -> Option<Cache> {
    let named = match &cli.command {
        Subcommand::Add(add) => add.cache.as_ref(),
        Subcommand::Update(update) => update.cache.as_ref(),
        Subcommand::Fetch(fetch) => fetch.cache.as_ref(),
        Subcommand::Init(init) => init.cache.as_ref(),
        Subcommand::Generate(_)
        | Subcommand::Diff(_)
        | Subcommand::Lint(_)
        | Subcommand::Vendor(_)
        | Subcommand::Remove(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_) => None,
    };
    named.map(Cache::new).or_else(Cache::user)
}

/// Plans over `answers`; `told` events are out already, each round repeats
/// the ones of the rounds before it.
fn turn(cli: &Cli, cache: Option<&Cache>, responses: Responses, told: usize) -> Outcome {
    match execute(cli.clone(), &responses) {
        None => {
            // A command of the binary itself is never given to this loop.
            drop(writeln!(std::io::stderr(), "this command has no plan yet"));
            Outcome::Failed
        }
        Some(Round::Requests { request, events }) => {
            events.iter().skip(told).for_each(tell);
            turn(cli, cache, fulfil(request, cache, responses), events.len())
        }
        Some(Round::Done { result, format, events }) => {
            events.iter().skip(told).for_each(tell);
            let verbosity = Verbosity::from((cli.quiet, cli.verbose));
            ended(result.map(|report| carry_out(report, verbosity)), format)
        }
    }
}

/// How the run ended: the plan's failure, the failure to carry its report out,
/// or the verdict.
fn ended(result: Result<Result<Verdict, file::Error>, Box<Error>>, format: Format) -> Outcome {
    let error = match result {
        Ok(Ok(Verdict::Clean)) => return Outcome::Clean,
        Ok(Ok(Verdict::Drift)) => return Outcome::Drift,
        Ok(Err(error)) => error.into(),
        Err(error) => *error,
    };
    // The person cancelled; there is nothing to tell them.
    if matches!(error, Error::Ask(ask::Error::Cancelled)) {
        return Outcome::Failed;
    }
    render::fail(&mut std::io::stderr(), [error], format)
}

/// `map` with `key` and `value` added.
fn with<K: Ord, V>(map: BTreeMap<K, V>, key: K, value: V) -> BTreeMap<K, V> {
    map.into_iter().chain([(key, value)]).collect()
}

/// `answers` and the answer to `need`. A need that no ported command plans yet
/// is refused as unsupported; the port of the command that plans it serves it.
fn fulfil(request: Request, cache: Option<&Cache>, responses: Responses) -> Responses {
    match request {
        Request::Read(path) => {
            let found = shell::found(&path);
            Responses { read: with(responses.read, path, found), ..responses }
        }
        Request::Npmrc(dir) => {
            let text = shell::npmrc_beside(&dir);
            Responses { npmrc: with(responses.npmrc, dir, text), ..responses }
        }
        Request::Packument { name, route } => {
            let text = shell::packument_text(&name, &route);
            Responses { packument: with(responses.packument, (name, route), text), ..responses }
        }
        Request::Lock(manifest) => {
            let lock = shell::lock_found(&manifest);
            Responses { lock: with(responses.lock, manifest, lock), ..responses }
        }
        Request::List(dir) => {
            let refusal = Err(unlisted(&dir));
            Responses { list: with(responses.list, dir, refusal), ..responses }
        }
        Request::Advisories { name, version, route } => {
            let text = shell::advisory_text(&name, &version, &route);
            Responses {
                advisories: with(responses.advisories, (name, version, route), text),
                ..responses
            }
        }
        Request::Install { package, tarball } => {
            let result = shell::install(cache, &package);
            Responses { install: with(responses.install, (*package, tarball), result), ..responses }
        }
        Request::Cached(release) => {
            let held = shell::in_cache(cache, &release);
            Responses { cached: with(responses.cached, release, held), ..responses }
        }
        Request::Describe(request) => {
            let module = shell::described(cache, &request);
            Responses { describe: with(responses.describe, request, module), ..responses }
        }
        Request::Lint(check) => {
            let found = shell::linted(&check);
            Responses { lint: with(responses.lint, check, found), ..responses }
        }
        Request::Choose { title, labels, asked } => {
            let picked = prompt::choose(title, &labels);
            Responses { choose: with(responses.choose, asked, picked), ..responses }
        }
        Request::Line { title, default, asked } => {
            let typed = prompt::line(&title, default.as_deref());
            Responses { line: with(responses.line, asked, typed), ..responses }
        }
    }
}

/// Why `dir` was not listed.
fn unlisted(dir: &Dir) -> file::Error {
    match dir {
        Dir::Folder(path) => file::Error::Read { path: path.clone(), cause: UNSUPPORTED },
        Dir::Cached { name, version } => {
            file::Error::Uncached { name: name.clone(), version: version.clone() }
        }
    }
}

/// A line of progress, for stderr.
fn tell(event: &Event) {
    // A closed stream only loses the lines, not the run.
    drop(writeln!(std::io::stderr(), "{event}"));
}

/// `report` done: its files in path order, then its lines.
fn carry_out(report: Report, verbosity: Verbosity) -> Result<Verdict, file::Error> {
    // shortcut: the mode of a file is not applied, until `vendor` is ported.
    report
        .files
        .into_iter()
        .try_for_each(|(path, (content, _))| write(path, &content, verbosity))?;
    // A closed stream only loses the lines, not the run.
    report
        .lines
        .iter()
        .cloned()
        .chain(report.warnings.iter().flat_map(|warning| render::warn(warning)))
        .for_each(|line| drop(writeln!(std::io::stdout(), "{line}")));
    Ok(report.verdict)
}

/// `content` as the whole of `path`, told when `verbosity` shows it.
fn write(path: PathBuf, content: &[u8], verbosity: Verbosity) -> Result<(), file::Error> {
    shell::replace(&path, content)
        .map_err(|error| file::Error::Write { path: path.clone(), cause: Cause(error.kind()) })?;
    let wrote = Event::Wrote(path);
    if wrote.level() <= verbosity {
        tell(&wrote);
    }
    Ok(())
}
