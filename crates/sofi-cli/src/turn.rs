//! The loop of a command that has a plan in `sofi_core`: plan over the
//! answers so far, bring what the plan stopped at, plan again, and at the end
//! write what the report asks and say what it says.

use std::{collections::BTreeMap, io::Write as _, ops::ControlFlow, path::PathBuf};

use sofi::Cache;
use sofi_core::{
    Cli, Request, Responses, Round, Subcommand, ask,
    error::Error,
    event::{Event, Verbosity},
    execute,
    file::{self, Cause, Dir},
    report::{ExitStatus, Format, Report},
};

use crate::{commands::generate, prompt, render, shell};

/// Runs `cli` to its end.
pub(crate) fn run(cli: &Cli) -> ExitStatus {
    turn(cli, cache_of(cli).as_ref())
}

/// The cache the command fills: the one `--cache` names, else the user's.
fn cache_of(cli: &Cli) -> Option<Cache> {
    let named = match &cli.command {
        Subcommand::Add(add) => add.cache.as_ref(),
        Subcommand::Update(update) => update.cache.as_ref(),
        Subcommand::Fetch(fetch) => fetch.cache.as_ref(),
        Subcommand::Init(init) => init.cache.as_ref(),
        Subcommand::Generate(generate) => generate.cache.as_ref(),
        Subcommand::Vendor(vendor) => vendor.cache.as_ref(),
        Subcommand::Diff(_)
        | Subcommand::Lint(_)
        | Subcommand::Remove(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_) => None,
    };
    named.map(Cache::new).or_else(Cache::user)
}

/// Rounds until the plan is done; a round that stops at a request goes on with
/// the answer, so the rounds never nest: a plan of thousands of requests does
/// not grow the stack.
fn turn(cli: &Cli, cache: Option<&Cache>) -> ExitStatus {
    std::iter::repeat(())
        .try_fold((Responses::default(), 0), |state, ()| round(cli, cache, state))
        .break_value()
        // The rounds repeat for ever: only a `Break` ends them.
        .unwrap_or(ExitStatus::Error)
}

/// Plans over `responses`; `told` events are out already, each round repeats
/// the ones of the rounds before it. Goes on with the answers to what it stops
/// at, or breaks with how the run ended.
fn round(
    cli: &Cli,
    cache: Option<&Cache>,
    (responses, told): (Responses, usize),
) -> ControlFlow<ExitStatus, (Responses, usize)> {
    match execute(cli.clone(), &responses) {
        None => {
            // A command of the binary itself is never given to this loop.
            drop(writeln!(std::io::stderr(), "this command has no plan yet"));
            ControlFlow::Break(ExitStatus::Error)
        }
        Some(Round::Requests { request, events }) => {
            events.iter().skip(told).for_each(tell);
            ControlFlow::Continue((fulfil(request, cli, cache, responses), events.len()))
        }
        Some(Round::Done { result, format, events }) => {
            events.iter().skip(told).for_each(tell);
            // `sofi gen` writes without a line per file, as it always has.
            let verbosity = matches!(cli.command, Subcommand::Generate(_))
                .then_some(Verbosity::Quiet)
                .unwrap_or_else(|| Verbosity::from((cli.quiet, cli.verbose)));
            ControlFlow::Break(ended(result.map(|report| carry_out(report, verbosity)), format))
        }
    }
}

/// How the run ended: the plan's failure, the failure to carry its report out,
/// or the report's own status.
fn ended(
    result: Result<Result<ExitStatus, file::Error>, Box<Error>>,
    format: Format,
) -> ExitStatus {
    let error = match result {
        Ok(Ok(status)) => return status,
        Ok(Err(error)) => error.into(),
        Err(error) => *error,
    };
    // The person cancelled; there is nothing to tell them.
    if matches!(error, Error::Ask(ask::Error::Cancelled)) {
        return ExitStatus::Error;
    }
    // A closed stderr loses the lines, not the failure.
    error
        .separately()
        .iter()
        .flat_map(|report| render::render(report.as_ref(), format))
        .for_each(|line| drop(writeln!(std::io::stderr(), "{line}")));
    ExitStatus::Error
}

/// `map` with `key` and `value` added.
fn with<K: Ord, V>(map: BTreeMap<K, V>, key: K, value: V) -> BTreeMap<K, V> {
    map.into_iter().chain([(key, value)]).collect()
}

/// `answers` and the answer to `need`. A need that no ported command plans yet
/// is refused as unsupported; the port of the command that plans it serves it.
fn fulfil(request: Request, cli: &Cli, cache: Option<&Cache>, responses: Responses) -> Responses {
    match request {
        Request::Read(path) => {
            let found = shell::found(&path);
            Responses { read: with(responses.read, path, found), ..responses }
        }
        Request::Npmrc(dir) => {
            let text = shell::npmrc_beside(&dir);
            Responses { npmrc: with(responses.npmrc, dir, text), ..responses }
        }
        Request::Packument { name, registry } => {
            let text = shell::packument_text(&name, &registry);
            Responses { packument: with(responses.packument, (name, registry), text), ..responses }
        }
        Request::List(dir) => {
            let files = listed(&dir, cli);
            Responses { list: with(responses.list, dir, files), ..responses }
        }
        Request::Advisories { id, registry } => {
            let text = shell::advisory_text(&id, &registry);
            Responses { advisories: with(responses.advisories, (id, registry), text), ..responses }
        }
        Request::Fetch { package, tarball } => {
            // A closed stream only loses the line, not the run.
            drop(writeln!(std::io::stderr(), "installing {}", package.id));
            let result = shell::fetch(cache, &package);
            Responses { fetch: with(responses.fetch, (*package, tarball), result), ..responses }
        }
        Request::Cached(key) => {
            let held = shell::in_cache(cache, &key);
            Responses { cached: with(responses.cached, key, held), ..responses }
        }
        Request::Describe(request) => {
            let module = shell::described(cache, &request);
            Responses { describe: with(responses.describe, request, module), ..responses }
        }
        Request::Lint(check) => {
            let found = shell::linted(&check);
            Responses { lint: with(responses.lint, check, found), ..responses }
        }
        Request::Generate(asked) => {
            let answer = generate::served::run(&asked, cache);
            Responses { generate: with(responses.generate, *asked, answer), ..responses }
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

/// The directory `cli` writes the files of a listed folder into, as it is now.
fn out_dir(cli: &Cli) -> Option<PathBuf> {
    let Subcommand::Vendor(vendor) = &cli.command else {
        return None;
    };
    std::fs::canonicalize(&vendor.dir).ok()
}

/// Where `dir` is and the files under it; a folder never lists the directory
/// `cli` writes into. The plan asks for a package of the cache by its folder.
fn listed(dir: &Dir, cli: &Cli) -> Result<(PathBuf, Vec<PathBuf>), file::Error> {
    match dir {
        Dir::Folder(path) => {
            let out = out_dir(cli);
            shell::listed(path, out.as_deref()).map(|files| (path.clone(), files))
        }
        Dir::Cached(id) => Err(file::Error::Uncached(id.clone())),
    }
}

/// A line of progress, for stderr.
fn tell(event: &Event) {
    // A closed stream only loses the lines, not the run.
    drop(writeln!(std::io::stderr(), "{event}"));
}

/// `report` done: its files in path order, then its lines.
fn carry_out(report: Report, verbosity: Verbosity) -> Result<ExitStatus, file::Error> {
    report
        .files
        .into_iter()
        .try_for_each(|(path, (content, mode))| write(path, &content, mode, verbosity))?;
    report.removed.iter().try_for_each(|path| {
        std::fs::remove_file(path)
            .map_err(|error| file::Error::Write { path: path.clone(), cause: Cause(error.kind()) })
    })?;
    // A closed stream only loses the lines, not the run.
    report
        .lines
        .iter()
        .cloned()
        .chain(report.warnings.iter().flat_map(|warning| render::warn(warning)))
        .for_each(|line| drop(writeln!(std::io::stdout(), "{line}")));
    report.stderr.iter().for_each(|line| drop(writeln!(std::io::stderr(), "{line}")));
    Ok(report.verdict)
}

/// `content` as the whole of `path` with `mode`, told when `verbosity` shows it.
fn write(
    path: PathBuf,
    content: &[u8],
    mode: Option<u32>,
    verbosity: Verbosity,
) -> Result<(), file::Error> {
    // A generated module may go into a directory that is not there yet.
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    let placed = parent
        .map(std::fs::create_dir_all)
        .unwrap_or(Ok(()))
        .and_then(|()| shell::replace(&path, content))
        .and_then(|()| mode.map(|mode| shell::chmod(&path, mode)).unwrap_or(Ok(())));
    placed
        .map_err(|error| file::Error::Write { path: path.clone(), cause: Cause(error.kind()) })?;
    let wrote = Event::Wrote(path);
    if wrote.level() <= verbosity {
        tell(&wrote);
    }
    Ok(())
}
