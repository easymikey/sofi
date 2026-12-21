//! Configured code generation for Cargo build scripts and the `sofi` command.
//!
//! Add `sofi = { package = "sofi-cli", version = "0.5" }` under
//! `[build-dependencies]`, then call `sofi::build()` in `build.rs`.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

use std::{
    collections::BTreeMap,
    io::Write as _,
    ops::ControlFlow,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
};

use sofi::build::bundle;
mod error;
mod explain;
mod generate;
mod render;
mod shell;
mod starter;
mod vendor_exec;

use clap::{FromArgMatches as _, Parser as _, error::ErrorKind};
use clap_complete::Shell;
use sofi::Cache;
use sofi_core::{
    Cli, Request, Requests, Responses, Round, Subcommand,
    advisory::AdvisoryRecord,
    error::Error,
    event::{Event, Verbosity},
    exchange::{PackumentMap, PackumentResponse, Registry},
    execute,
    fetch::{self, RegistryError, TarballChangePolicy},
    file::{self, Cause, Dir},
    package_name::{PackageId, PackageName},
    report::{ExitStatus, Expected, FileChanges, FileOp, FileRole, Format, Report, WritePolicy},
};
use sofi_fs::OutputSnapshot;

fn binary_command() -> clap::Command {
    sofi_core::cli::binary_command().version(env!("CARGO_PKG_VERSION"))
}

/// Runs the command with the arguments of this process.
///
/// # Examples
///
/// ```no_run
/// fn main() -> std::process::ExitCode { sofi_cli::command() }
/// ```
pub fn command() -> ExitCode {
    let mut matches = match binary_command().try_get_matches() {
        Ok(matches) => matches,
        Err(error) => return print_clap(error),
    };
    if let Some(args) = matches.subcommand_matches("explain") {
        return explain::run(args);
    }
    let cli = match Cli::from_arg_matches_mut(&mut matches) {
        Ok(cli) => cli,
        Err(error) => return print_clap(error.format(&mut binary_command())),
    };
    match &cli.command {
        Subcommand::New { name } => write_out(starter::run(name, cli.quiet)),
        Subcommand::Generate(args) => ExitCode::from(run_generate(&cli, args)),
        Subcommand::Completions(args) => write_out(Ok(completion_script(args.shell))),
        Subcommand::Man(args) => write_out(match &args.dir {
            Some(dir) => man_pages(dir),
            None => man_page(args.command.as_deref()),
        }),
        Subcommand::Add(_)
        | Subcommand::Registry(_)
        | Subcommand::Diff(_)
        | Subcommand::Fetch(_)
        | Subcommand::Init(_)
        | Subcommand::Remove(_)
        | Subcommand::Update(_)
        | Subcommand::Vendor(_)
        | Subcommand::Sync(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_)
        | Subcommand::Lint(_) => ExitCode::from(run(&cli)),
    }
}

/// Generates the libraries in the package's `sofi.toml` under Cargo's `OUT_DIR`.
///
/// Each configured `output` is relative to `OUT_DIR`. A registry library and
/// its dependencies must already be in the cache at the versions in `[pins]`.
/// Cargo watches the configuration, manifests and local type inputs.
///
/// # Errors
///
/// Returns the generation diagnostic when a configuration, pinned library,
/// manifest, or output cannot be used.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// sofi_cli::build()?;
/// # Ok(())
/// # }
/// ```
pub fn build() -> miette::Result<()> {
    let cli = Cli::try_parse_from(["sofi", "gen"]).map_err(error::BuildArguments)?;
    let cache = cache_of(&cli);
    let http = shell::HttpPool::new();
    let env = ShellEnv { cli: &cli, cache: cache.as_ref(), http: &http };
    std::iter::repeat(())
        .try_fold(Responses::default(), |responses, ()| build_round(env, responses))
        .break_value()
        .unwrap_or_else(|| Err(miette::miette!(code = "SOFI0003", "generation stopped")))
}

fn generate_only(requests: &Requests) -> Option<&sofi_core::exchange::CodegenRequest> {
    if requests.len() != 1 {
        return None;
    }
    match requests.first()? {
        Request::Generate(request) => Some(request),
        Request::SofiVersion
        | Request::Read(_)
        | Request::CopyCheck(_)
        | Request::List(_)
        | Request::Npmrc(_)
        | Request::Packument { .. }
        | Request::Advisories { .. }
        | Request::Fetch { .. }
        | Request::Cached(_)
        | Request::CompareManifests(_)
        | Request::Lint(_)
        | Request::Vendor(_) => None,
    }
}

fn build_round(
    env: ShellEnv<'_>,
    responses: Responses,
) -> ControlFlow<miette::Result<()>, Responses> {
    match execute(env.cli.clone(), &responses) {
        Some(Round::Requests { requests, .. }) => match generate_only(&requests) {
            Some(request) => ControlFlow::Break(build_jobs(request, env.cache, &responses)),
            None => ControlFlow::Continue(fulfil(requests, env, responses)),
        },
        Some(Round::Done { result: Err(error), .. }) => {
            ControlFlow::Break(Err(render::build_report(*error)))
        }
        Some(Round::Done { result: Ok(_), .. }) | None => ControlFlow::Break(Err(miette::miette!(
            code = "SOFI0003",
            "the configuration produced no generation request"
        ))),
    }
}

fn watch_config_input(
    input: &Result<file::File, file::Error>,
    out: &Path,
    stdout: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let path = match input {
        Ok(file::File::Found { path, .. }) => path.clone(),
        Ok(file::File::Missing { path }) if path.ends_with("sofi.toml") => {
            sofi_fs::absent_watch_path(path, out)?
        }
        _ => return Ok(()),
    };
    let path = path.display().to_string();
    if path.contains(['\r', '\n']) {
        writeln!(stdout, "cargo::warning=not watched, the path has a line break: {path:?}")
    } else {
        writeln!(stdout, "cargo::rerun-if-changed={path}")
    }
}

fn build_jobs(
    request: &sofi_core::exchange::CodegenRequest,
    cache: Option<&Cache>,
    responses: &Responses,
) -> miette::Result<()> {
    let mut stdout = std::io::stdout().lock(); // mut: Write takes a mutable receiver.
    ["XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"]
        .into_iter()
        .try_for_each(|name| writeln!(stdout, "cargo::rerun-if-env-changed={name}"))
        .map_err(error::BuildOutput)?;
    let out = std::env::var_os("OUT_DIR")
        .ok_or_else(|| miette::miette!(code = "SOFI0507", "OUT_DIR is not set"))?;
    responses
        .read
        .values()
        .try_for_each(|input| watch_config_input(input, Path::new(&out), &mut stdout))
        .map_err(error::BuildOutput)?;
    drop(stdout);
    let jobs = generate::configured::jobs(request, cache).map_err(error::JobErrors)?;
    let plan: sofi::Codegen =
        jobs.iter().map(|(_, job)| job.plan_at(job.output().root())).collect();
    plan.run().map_err(|errors| render::generation_report(&errors))
}

fn run_generate(cli: &Cli, args: &sofi_core::cli::Generate) -> ExitStatus {
    match generate::generate_from_flags(args) {
        Some(report) => finish_command(
            Ok(carry_out(report, cli, args.format, &Responses::default())),
            args.format,
        ),
        None => run(cli),
    }
}

/// Writes a generated page to stdout, or prints why there is none.
fn write_out(page: Result<Vec<u8>, clap::Error>) -> ExitCode {
    match page {
        Ok(bytes) => {
            // A closed stream only loses the page, not the run.
            drop(std::io::stdout().write_all(&bytes));
            ExitCode::SUCCESS
        }
        Err(error) => print_clap(error),
    }
}

fn safe_argument(value: &str) -> &str {
    // Credentials may be in the authority, query or fragment.
    let userinfo = value.rsplit_once('@').is_some_and(|(user, _)| user.contains(':'));
    if userinfo || (value.contains("//") && value.contains(['@', '?', '#'])) {
        "<redacted URL>"
    } else {
        value
    }
}

fn redact_url(error: &mut clap::Error, key: clap::error::ContextKind) {
    use clap::error::ContextValue;

    let Some(ContextValue::String(value)) = error.get(key) else { return };
    let safe = safe_argument(value);
    if safe == value {
        return;
    }
    let safe = safe.to_owned();
    // Clap also prints the source, which can independently echo the value
    // (for example RuleError::NotARule). Keep the context but not that source.
    if std::error::Error::source(error).is_some() && key == clap::error::ContextKind::InvalidValue {
        let mut sanitized = clap::Error::new(error.kind()).with_cmd(&binary_command());
        error.context().for_each(|(kind, context)| drop(sanitized.insert(kind, context.clone())));
        *error = sanitized;
    }
    drop(error.insert(key, ContextValue::String(safe)));
    // Clap can also repeat the rejected option in a preformatted tip.
    drop(error.remove(clap::error::ContextKind::Suggested));
}

// Clap preserves FromStr failures as sources. Custom parsers that must hide the
// original input instead attach the code to their preformatted error.
fn clap_code(error: &clap::Error) -> String {
    use clap::error::{ContextKind, ContextValue};
    if let Some(ContextValue::String(code)) = error.get(ContextKind::Custom)
        && let Some(entry) = sofi_core::diagnostics::lookup(code)
    {
        return entry.code.to_owned();
    }
    if let Some(code) = std::error::Error::source(error).and_then(argument_code) {
        return code;
    }
    if matches!(error.kind(), ErrorKind::Io | ErrorKind::Format) {
        "SOFI0003".to_owned()
    } else {
        "SOFI0001".to_owned()
    }
}

fn argument_code(source: &(dyn std::error::Error + 'static)) -> Option<String> {
    use sofi_core::{
        codegen::{GlobProblem, RuleError},
        config::AssetPathError,
        range::ParseError,
    };

    if let Some(problem) = source.downcast_ref::<GlobProblem>() {
        return Some(problem.diagnostic_code().to_owned());
    }
    if let Some(problem) = source.downcast_ref::<RuleError>() {
        return Some(problem.diagnostic_code().to_owned());
    }
    source
        .downcast_ref::<ParseError>()
        .and_then(miette::Diagnostic::code)
        .or_else(|| source.downcast_ref::<AssetPathError>().and_then(miette::Diagnostic::code))
        .map(|code| code.to_string())
}

fn print_clap(mut error: clap::Error) -> ExitCode {
    use clap::error::ContextKind;

    let code = clap_code(&error);
    // Misplaced registry URLs can reach clap before the registry validator.
    let rejected =
        [ContextKind::InvalidArg, ContextKind::InvalidValue, ContextKind::InvalidSubcommand];
    for key in rejected {
        redact_url(&mut error, key);
    }
    drop(error.print());
    if !error.use_stderr() {
        return ExitCode::SUCCESS;
    }
    drop(writeln!(std::io::stderr(), "Run `sofi explain {code}` for more information."));
    ExitCode::from(2)
}

/// The completion script of `shell`, built from the clap definitions.
fn completion_script(shell: Shell) -> Vec<u8> {
    let mut script = Vec::new(); // mut: clap_complete writes through `&mut`
    clap_complete::generate(shell, &mut binary_command(), "sofi", &mut script);
    if shell == Shell::Bash {
        [script.as_slice(), include_bytes!("manifest-completion.bash")].concat()
    } else {
        script
    }
}

/// The roff page of the command `name` (a name or an alias), or of `sofi` when
/// there is none.
fn man_page(name: Option<&str>) -> Result<Vec<u8>, clap::Error> {
    let mut top = binary_command(); // mut: `build` takes `&mut self`
    // `build` names the subcommands `sofi-gen`, as the page title wants.
    top.build();
    let command = match name {
        None => top,
        Some(name) => match top.find_subcommand(name).cloned() {
            Some(command) => command,
            None => {
                return Err(top.error(
                    ErrorKind::InvalidSubcommand,
                    format!("no command `{}`", safe_argument(name)),
                ));
            }
        },
    };
    let mut page = Vec::new(); // mut: clap_mangen writes through `&mut`
    clap_mangen::Man::new(command)
        .render(&mut page)
        .map_err(|error| clap::Error::raw(ErrorKind::Io, format!("{error}\n")))?;
    Ok(page)
}

/// Writes the page of `sofi` and of each command into `dir`; nothing is left
/// to print.
fn man_pages(dir: &Path) -> Result<Vec<u8>, clap::Error> {
    std::fs::create_dir_all(dir)
        .and_then(|()| clap_mangen::generate_to(binary_command(), dir))
        .map(|()| Vec::new())
        .map_err(|error| clap::Error::raw(ErrorKind::Io, format!("{error}\n")))
}

/// Runs `cli` to its end, for a command that has a plan in `sofi_core`: plan
/// over the answers so far, bring what the plan stopped at, plan again, and at
/// the end write what the report asks and say what it says.
fn run(cli: &Cli) -> ExitStatus {
    run_with_cache(cli, cache_of(cli).as_ref())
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
        Subcommand::Sync(sync) => sync.cache.as_ref(),
        Subcommand::Lint(lint) => lint.cache.as_ref(),
        Subcommand::Diff(_)
        | Subcommand::Registry(_)
        | Subcommand::Remove(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_)
        | Subcommand::Completions(_)
        | Subcommand::New { .. }
        | Subcommand::Man(_) => None,
    };
    named.map(Cache::new).or_else(Cache::user)
}

/// Rounds until the plan is done; a round that stops at a request goes on with
/// the answer, so the rounds never nest: a plan of thousands of requests does
/// not grow the stack.
fn run_with_cache(cli: &Cli, cache: Option<&Cache>) -> ExitStatus {
    let http = shell::HttpPool::new();
    let env = ShellEnv { cli, cache, http: &http };
    std::iter::repeat(())
        .try_fold((Responses::default(), 0), |state, ()| round(env, state))
        .break_value()
        // The rounds repeat for ever: only a `Break` ends them.
        .unwrap_or(ExitStatus::Error)
}

/// Plans over `responses`; `printed_events` events are out already, each round repeats
/// the ones of the rounds before it. Goes on with the answers to what it stops
/// at, or breaks with how the run ended.
fn round(
    env: ShellEnv<'_>,
    (responses, printed_events): (Responses, usize),
) -> ControlFlow<ExitStatus, (Responses, usize)> {
    match execute(env.cli.clone(), &responses) {
        None => {
            // A command of the binary itself is never given to this loop.
            drop(writeln!(std::io::stderr(), "this command has no plan yet"));
            ControlFlow::Break(ExitStatus::Error)
        }
        Some(Round::Requests { requests, events }) => {
            events.iter().skip(printed_events).for_each(print_event);
            ControlFlow::Continue((fulfil(requests, env, responses), events.len()))
        }
        Some(Round::Done { result, format, events }) => {
            events.iter().skip(printed_events).for_each(print_event);
            ControlFlow::Break(finish_command(
                result.map(|report| carry_out(report, env.cli, format, &responses)),
                format,
            ))
        }
    }
}

/// How the run ended: the plan's failure, the failure to carry its report out,
/// or the report's own status.
fn finish_command(
    result: Result<Result<ExitStatus, file::Error>, Box<Error>>,
    format: Format,
) -> ExitStatus {
    let error = match result {
        Ok(Ok(status)) => return status,
        Ok(Err(error)) => error.into(),
        Err(error) => *error,
    };
    // A closed stderr loses the lines, not the failure.
    error
        .separately()
        .iter()
        .flat_map(|report| render::render(report.as_ref(), format))
        .for_each(|line| drop(writeln!(std::io::stderr(), "{line}")));
    ExitStatus::Error
}

/// `map` with `key` and `value` added.
fn with<K: Ord, V>(mut map: BTreeMap<K, V>, key: K, value: V) -> BTreeMap<K, V> {
    map.entry(key).insert_entry(value);
    map
}

#[derive(Clone, Copy)]
struct ShellEnv<'a> {
    cli: &'a Cli,
    cache: Option<&'a Cache>,
    http: &'a shell::HttpPool,
}

enum NetRequest {
    Packument { name: PackageName, registry: Registry },
    Advisories { id: PackageId, registry: Registry },
    Fetch { package: Box<fetch::Package>, tarball_change_policy: TarballChangePolicy },
}

enum NetResponse {
    Packument((PackageName, Registry), Result<PackumentResponse, RegistryError>),
    Advisories((PackageId, Registry), Result<Vec<AdvisoryRecord>, RegistryError>),
    Fetch((fetch::Package, TarballChangePolicy), Result<fetch::FetchOutcome, fetch::Error>),
}

struct NetBatch<'a> {
    requests: &'a [NetRequest],
    next: AtomicUsize,
    env: ShellEnv<'a>,
    packuments: &'a PackumentMap,
}

fn run_net_worker(batch: &NetBatch<'_>) -> Vec<(usize, NetResponse)> {
    std::iter::from_fn(|| next_net_reply(batch)).collect()
}

fn next_net_reply(batch: &NetBatch<'_>) -> Option<(usize, NetResponse)> {
    let index = batch.next.fetch_add(1, Ordering::Relaxed);
    let request = batch.requests.get(index)?;
    Some((index, run_net_one(request, batch.env, batch.packuments)))
}

fn spawn_net_worker<'scope>(
    batch: &'scope NetBatch<'scope>,
    scope: &'scope std::thread::Scope<'scope, '_>,
) -> std::thread::ScopedJoinHandle<'scope, Vec<(usize, NetResponse)>> {
    scope.spawn(|| run_net_worker(batch))
}

fn join_net_worker(
    handle: std::thread::ScopedJoinHandle<'_, Vec<(usize, NetResponse)>>,
) -> Vec<(usize, NetResponse)> {
    handle.join().unwrap_or_else(|err| std::panic::resume_unwind(err))
}

/// Performs all requests in a wavefront (bounding network work across at most 4
/// threads) and merges their responses deterministically for the next round.
fn fulfil(requests: Requests, env: ShellEnv<'_>, mut responses: Responses) -> Responses {
    let net: Vec<_> = requests
        .into_iter()
        .filter_map(|request| fulfil_or_defer(request, env, &mut responses))
        .collect();
    fulfil_net(&net, env, responses)
}

/// Record local replies immediately and defer network requests to the parallel batch.
fn fulfil_or_defer(
    request: Request,
    env: ShellEnv<'_>,
    responses: &mut Responses,
) -> Option<NetRequest> {
    match request {
        Request::Packument { name, registry } => {
            return Some(NetRequest::Packument { name, registry });
        }
        Request::Advisories { id, registry } => {
            return Some(NetRequest::Advisories { id, registry });
        }
        Request::Fetch { package, tarball_change_policy } => {
            return Some(NetRequest::Fetch { package, tarball_change_policy });
        }
        Request::SofiVersion => responses.sofi_version = Some(sofi::VERSION),
        Request::Read(path) => {
            let file = shell::read_file(&path);
            responses.read.entry(path).insert_entry(file);
        }
        Request::CopyCheck(pair) => {
            let status = shell::check_copy(&pair);
            responses.copy_check.entry(pair).insert_entry(status);
        }
        Request::Npmrc(dir) => {
            let text = shell::npmrc_beside(&dir);
            responses.npmrc.entry(dir).insert_entry(text);
        }
        Request::List(dir) => {
            let files = list_directory(&dir);
            responses.list.entry(dir).insert_entry(files);
        }
        Request::Cached(key) => {
            let location = shell::in_cache(env.cache, &key);
            responses.cached.entry(key).insert_entry(location);
        }
        Request::CompareManifests(comparison) => {
            let diff = shell::compare_manifests(env.cache, &comparison);
            responses.manifest_diffs.entry(comparison).insert_entry(diff);
        }
        Request::Lint(request) => {
            let findings = shell::lint_markup(env.cache, &request);
            responses.lint.entry(request).insert_entry(findings);
        }
        Request::Generate(request) => {
            let response = generate::configured::plan(&request, env.cache);
            responses.generate.entry(*request).insert_entry(response);
        }
        Request::Vendor(request) => {
            let response = vendor_exec::plan(&request, env.cache);
            responses.vendor.entry(*request).insert_entry(response);
        }
    }
    None
}

fn run_net_one(request: &NetRequest, env: ShellEnv<'_>, packuments: &PackumentMap) -> NetResponse {
    match request {
        NetRequest::Packument { name, registry } => {
            let response = shell::fetch_packument(env.http, name, registry);
            NetResponse::Packument((name.clone(), registry.clone()), response)
        }
        NetRequest::Advisories { id, registry } => {
            let advisories = shell::advisories(env.http, id, registry);
            NetResponse::Advisories((id.clone(), registry.clone()), advisories)
        }
        NetRequest::Fetch { package, tarball_change_policy } => {
            let outcome = shell::fetch(env.http, env.cache, package, packuments);
            NetResponse::Fetch(((**package).clone(), *tarball_change_policy), outcome)
        }
    }
}

fn record_net(responses: Responses, reply: NetResponse) -> Responses {
    match reply {
        NetResponse::Packument(key, response) => {
            Responses { packument: with(responses.packument, key, response), ..responses }
        }
        NetResponse::Advisories(key, advisories) => {
            Responses { advisories: with(responses.advisories, key, advisories), ..responses }
        }
        NetResponse::Fetch(key, outcome) => {
            Responses { fetch: with(responses.fetch, key, outcome), ..responses }
        }
    }
}

fn fulfil_net(net: &[NetRequest], env: ShellEnv<'_>, responses: Responses) -> Responses {
    if let [single] = net {
        let reply = run_net_one(single, env, &responses.packument);
        return record_net(responses, reply);
    }
    if net.is_empty() {
        return responses;
    }
    let batch = NetBatch {
        requests: net,
        next: AtomicUsize::new(0),
        env,
        packuments: &responses.packument,
    };
    let mut results = std::thread::scope(|scope| {
        let handles: Vec<_> =
            (0..net.len().min(4)).map(|_| spawn_net_worker(&batch, scope)).collect();
        handles.into_iter().flat_map(join_net_worker).collect::<Vec<_>>()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().fold(responses, |acc, (_, reply)| record_net(acc, reply))
}

/// Lists the requested package or destination with the plan's resolved output directory.
fn list_directory(dir: &Dir) -> Result<(PathBuf, Vec<PathBuf>), file::Error> {
    let (path, files) = match dir {
        Dir::Folder(path) => (path, shell::list_package_files(path, None, None)?),
        Dir::VendorSource { root, out, files } => {
            (root, shell::list_package_files(root, Some(out), files.as_deref())?)
        }
        Dir::VendorDestination { root, out } => (root, shell::list_vendored_files(root, out)?),
        Dir::Cached(id) => return Err(file::Error::Uncached(id.clone())),
    };
    Ok((path.clone(), files))
}

/// A line of progress, for stderr.
fn print_event(event: &Event) {
    // A closed stream only loses the lines, not the run.
    drop(writeln!(std::io::stderr(), "{event}"));
}

/// Applies `report.changes` in a staged transaction and prints the report.
fn carry_out(
    report: Report,
    cli: &Cli,
    format: Format,
    responses: &Responses,
) -> Result<ExitStatus, file::Error> {
    // `sofi gen` writes without a line per file, as it always has.
    let verbosity = if matches!(cli.command, Subcommand::Generate(_)) {
        Verbosity::Quiet
    } else {
        Verbosity::from((cli.quiet, cli.verbose))
    };
    let quiet_pins = cli.quiet
        && format == Format::Json
        && matches!(cli.command, Subcommand::Add(_) | Subcommand::Update(_));
    commit_changes(report.changes, responses, verbosity)?;
    // A closed stream only loses the lines, not the run.
    report.lines.iter().for_each(|line| drop(writeln!(std::io::stdout(), "{line}")));
    report
        .stderr
        .into_iter()
        .filter(|_| !quiet_pins)
        .chain(report.warnings.iter().flat_map(|warning| render::render(warning, format)))
        .chain(
            report
                .errors
                .iter()
                .flat_map(|errors| errors.iter())
                .flat_map(|error| render::render(&render::GenerationError(error), format)),
        )
        .for_each(|line| drop(writeln!(std::io::stderr(), "{line}")));
    Ok(report.status)
}

struct ProjectEdit<'r> {
    path: PathBuf,
    original: &'r file::File,
    bytes: Vec<u8>,
    order: u8,
}

enum StagedSource {
    Bytes(Vec<u8>),
    Copy(PathBuf),
}

struct GeneratedWrite {
    path: PathBuf,
    source: StagedSource,
    guard_root: Option<PathBuf>,
    original: Option<OutputSnapshot>,
    mode: Option<u32>,
    role: FileRole,
}

struct GeneratedRemove {
    path: PathBuf,
    guard_root: PathBuf,
    original: Option<OutputSnapshot>,
}

struct PartitionedChanges<'r>(Vec<ClassifiedOp<'r>>);

impl<'r> PartitionedChanges<'r> {
    fn project_edits(&self) -> Vec<&ProjectEdit<'r>> {
        let mut edits: Vec<_> = self
            .0
            .iter()
            .filter_map(|op| match op {
                ClassifiedOp::Project(edit) => Some(edit),
                ClassifiedOp::Write(_) | ClassifiedOp::Remove(_) => None,
            })
            .collect();
        edits.sort_by_key(|edit| edit.order);
        edits
    }

    fn writes(&self) -> impl Iterator<Item = &GeneratedWrite> {
        self.0.iter().filter_map(|op| match op {
            ClassifiedOp::Write(write) => Some(write),
            ClassifiedOp::Project(_) | ClassifiedOp::Remove(_) => None,
        })
    }

    fn into_removes(self) -> impl Iterator<Item = GeneratedRemove> {
        self.0.into_iter().filter_map(|op| match op {
            ClassifiedOp::Remove(remove) => Some(remove),
            ClassifiedOp::Project(_) | ClassifiedOp::Write(_) => None,
        })
    }
}

enum ClassifiedOp<'r> {
    Project(ProjectEdit<'r>),
    Write(GeneratedWrite),
    Remove(GeneratedRemove),
}

struct StagedWrite<'a> {
    temp: tempfile::TempPath,
    write: &'a GeneratedWrite,
}

/// Validates the batch and stages all outputs before committing guarded project edits,
/// ordinary outputs, module roots and finally removals. Each publication is separate.
fn commit_changes(
    changes: FileChanges,
    responses: &Responses,
    verbosity: Verbosity,
) -> Result<(), file::Error> {
    let grouped = partition_changes(changes, responses)?;
    let staged = grouped.writes().map(stage_generated).collect::<Result<Vec<_>, _>>()?;
    grouped
        .project_edits()
        .into_iter()
        .try_for_each(|edit| commit_project_edit(edit, verbosity))?;
    let (module_roots, ordinary): (Vec<_>, Vec<_>) =
        staged.into_iter().partition(|item| item.write.role == FileRole::ModuleRoot);
    ordinary
        .into_iter()
        .chain(module_roots)
        .try_for_each(|item| persist_staged(item, verbosity))?;
    grouped.into_removes().try_for_each(execute_remove)
}

fn partition_changes(
    changes: FileChanges,
    responses: &Responses,
) -> Result<PartitionedChanges<'_>, file::Error> {
    changes
        .into_ops()
        .into_iter()
        .map(|entry| classify_op(entry, responses))
        .filter_map(Result::transpose)
        .collect::<Result<_, _>>()
        .map(PartitionedChanges)
}

fn classify_op(
    (path, op): (PathBuf, FileOp),
    responses: &Responses,
) -> Result<Option<ClassifiedOp<'_>>, file::Error> {
    match op {
        FileOp::Write { bytes, policy: WritePolicy::GuardedProject { expected, order } } => {
            prepare_project_edit(path, bytes, (expected, order), responses)
                .map(|edit| Some(ClassifiedOp::Project(edit)))
        }
        FileOp::Write { bytes, policy: WritePolicy::Reconciled { guard_root, original } } => {
            let snapshot =
                original.as_deref().map(snapshot_text).unwrap_or(OutputSnapshot::Missing);
            check_destination(Some(&guard_root), &path, Some(snapshot))?;
            Ok(Some(ClassifiedOp::Write(GeneratedWrite {
                role: FileRole::for_path(&path),
                path,
                source: StagedSource::Bytes(bytes),
                guard_root: Some(guard_root),
                original: Some(snapshot),
                mode: None,
            })))
        }
        FileOp::Write { bytes, policy: WritePolicy::Generated { guard_root, mode, role } } => {
            validate_generated_write(GeneratedWrite {
                path,
                source: StagedSource::Bytes(bytes),
                guard_root,
                original: None,
                mode,
                role,
            })
            .map(|opt| opt.map(ClassifiedOp::Write))
        }
        FileOp::Copy { from, guard_root, mode } => validate_generated_write(GeneratedWrite {
            path,
            source: StagedSource::Copy(from),
            guard_root,
            original: None,
            mode,
            role: FileRole::Ordinary,
        })
        .map(|opt| opt.map(ClassifiedOp::Write)),
        FileOp::Remove { guard_root, original } => {
            let original = original.as_deref().map(snapshot_text);
            check_destination(Some(&guard_root), &path, original)?;
            Ok(Some(ClassifiedOp::Remove(GeneratedRemove { path, guard_root, original })))
        }
    }
}

fn snapshot_text(text: &str) -> OutputSnapshot {
    OutputSnapshot::from(text.as_bytes())
}

fn check_destination(
    root: Option<&Path>,
    path: &Path,
    original: Option<OutputSnapshot>,
) -> Result<(), file::Error> {
    if let Some(root) = root {
        check_link(root, path)?;
    }
    if let Some(original) = original {
        original.verify(path).map_err(|error| write_error(path.to_owned(), Cause::from(&error)))?;
    }
    Ok(())
}

fn prepare_project_edit(
    path: PathBuf,
    bytes: Vec<u8>,
    (expected, order): (Expected, u8),
    responses: &Responses,
) -> Result<ProjectEdit<'_>, file::Error> {
    let changed = || file::Error::ConfigChanged { path: path.clone() };
    let original = responses.read.get(&path).ok_or_else(changed)?.as_ref().map_err(Clone::clone)?;
    shell::check_project_edit(&path, expected, original)?;
    Ok(ProjectEdit { path, original, bytes, order })
}

fn validate_generated_write(write: GeneratedWrite) -> Result<Option<GeneratedWrite>, file::Error> {
    check_destination(write.guard_root.as_deref(), &write.path, write.original)?;
    let existing = std::fs::metadata(&write.path);
    if existing.as_ref().is_ok_and(std::fs::Metadata::is_dir) {
        return Err(write_error(write.path, Cause::from(std::io::ErrorKind::IsADirectory)));
    }
    let unchanged = match &write.source {
        StagedSource::Bytes(bytes) => {
            // Staging checks metadata again after creating missing parents.
            write.mode.is_none() && existing.is_ok() && shell::output_matches(&write.path, bytes)?
        }
        StagedSource::Copy(from) => check_copy_source(from)?,
    };
    Ok((!unchanged).then_some(write))
}

fn check_copy_source(from: &Path) -> Result<bool, file::Error> {
    if std::fs::symlink_metadata(from).is_ok_and(|meta| meta.is_symlink()) {
        return Err(file::Error::Symlink { link: from.to_owned() });
    }
    Ok(false)
}

fn stage_generated(write: &GeneratedWrite) -> Result<StagedWrite<'_>, file::Error> {
    let failed = |error: std::io::Error| write_error(write.path.clone(), Cause::from(&error));
    let parent = write
        .path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(failed)?;
    let existing_permissions = match std::fs::metadata(&write.path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        result => write.mode.is_none().then_some(result.map_err(failed)?.permissions()),
    };
    let temp = match &write.source {
        StagedSource::Bytes(bytes) => {
            stage_bytes(parent, bytes, write.mode, existing_permissions).map_err(failed)?
        }
        StagedSource::Copy(from) => {
            stage_copy(parent, from, write.mode, existing_permissions).map_err(failed)?
        }
    };
    Ok(StagedWrite { temp, write })
}

fn stage_bytes(
    parent: &Path,
    bytes: &[u8],
    mode: Option<u32>,
    existing: Option<std::fs::Permissions>,
) -> std::io::Result<tempfile::TempPath> {
    let temp = tempfile::Builder::new().prefix(".sofi-tmp-").make_in(parent, create_new_file)?;
    apply_staged_permissions(temp.as_file(), mode, existing)?;
    temp.as_file().write_all(bytes)?;
    Ok(temp.into_temp_path())
}

fn stage_copy(
    parent: &Path,
    from: &Path,
    mode: Option<u32>,
    existing: Option<std::fs::Permissions>,
) -> std::io::Result<tempfile::TempPath> {
    let temp = tempfile::Builder::new()
        .prefix(".sofi-tmp-")
        .make_in(parent, |tmp_path| std::fs::copy(from, tmp_path).map(drop))?;
    apply_copied_permissions(temp.path(), mode, existing)?;
    Ok(temp.into_temp_path())
}

fn create_new_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::create_new(path)
}

#[cfg(unix)]
fn apply_copied_permissions(
    path: &Path,
    mode: Option<u32>,
    existing: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    if let Some(bits) = mode {
        let current = std::fs::metadata(path)?.permissions().mode() & 0o7777;
        return (current != bits)
            .then(|| std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)))
            .transpose()
            .map(drop);
    }
    if let Some(perms) = existing {
        return std::fs::set_permissions(path, perms);
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_copied_permissions(
    path: &Path,
    _: Option<u32>,
    existing: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    if let Some(perms) = existing {
        return std::fs::set_permissions(path, perms);
    }
    Ok(())
}

#[cfg(unix)]
fn apply_staged_permissions(
    file: &std::fs::File,
    mode: Option<u32>,
    existing: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    if let Some(bits) = mode {
        return file.set_permissions(std::fs::Permissions::from_mode(bits));
    }
    if let Some(perms) = existing {
        return file.set_permissions(perms);
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_staged_permissions(
    file: &std::fs::File,
    _: Option<u32>,
    existing: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    if let Some(perms) = existing {
        return file.set_permissions(perms);
    }
    Ok(())
}

fn commit_project_edit(edit: &ProjectEdit<'_>, verbosity: Verbosity) -> Result<(), file::Error> {
    if shell::replace_project_file(edit.original, &edit.bytes)? {
        report_write(edit.path.clone(), verbosity);
    }
    Ok(())
}

fn persist_staged(item: StagedWrite<'_>, verbosity: Verbosity) -> Result<(), file::Error> {
    let write = item.write;
    check_destination(write.guard_root.as_deref(), &write.path, write.original)?;
    match write.original {
        Some(OutputSnapshot::Missing) => item.temp.persist_noclobber(&write.path),
        Some(OutputSnapshot::Present(_)) | None => item.temp.persist(&write.path),
    }
    .map_err(|err| write_error(write.path.clone(), Cause::from(&err.error)))?;
    report_write(write.path.clone(), verbosity);
    Ok(())
}

fn execute_remove(remove: GeneratedRemove) -> Result<(), file::Error> {
    check_destination(Some(&remove.guard_root), &remove.path, remove.original)?;
    std::fs::remove_file(&remove.path)
        .map_err(|error| write_error(remove.path, Cause::from(&error)))
}

fn write_error(path: PathBuf, cause: Cause) -> file::Error {
    file::Error::Write { path, cause }
}

pub(crate) fn link_under_io(root: &Path, path: &Path) -> std::io::Result<Option<PathBuf>> {
    sofi::link_under(root, path)
}

fn check_link(root: &Path, path: &Path) -> Result<(), file::Error> {
    match link_under_io(root, path)
        .map_err(|error| write_error(path.to_owned(), Cause::from(&error)))?
    {
        Some(link) => Err(file::Error::Symlink { link }),
        None => Ok(()),
    }
}

fn report_write(path: PathBuf, verbosity: Verbosity) {
    let wrote = Event::Wrote(path);
    if wrote.level() <= verbosity {
        print_event(&wrote);
    }
}

#[cfg(test)]
mod tests {
    use crate::*;
    use sofi_core::exchange::{CodegenChanges, CodegenResponse, RunOptions};

    #[test]
    fn clap_preserves_the_typed_asset_path_failure() {
        let parser = clap::value_parser!(sofi_core::config::AssetPath);
        let error = clap::Command::new("sofi")
            .arg(clap::Arg::new("asset").value_parser(parser))
            .try_get_matches_from(["sofi", "../outside"])
            .unwrap_err();
        assert_eq!(clap_code(&error), "SOFI0232");
    }

    #[test]
    fn build_preserves_the_config_diagnostic() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("sofi.toml"), "").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "tests::check_build_config_error"])
            .current_dir(project.path())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "run in the temporary project by build_preserves_the_config_diagnostic"]
    fn check_build_config_error() {
        let report = build().unwrap_err();
        assert!(report.downcast_ref::<Error>().is_some(), "{report:?}");
        let problem = report
            .diagnostic_source()
            .and_then(miette::Diagnostic::related)
            .and_then(|mut problems| problems.next())
            .unwrap();
        assert!(problem.help().is_some(), "{problem:?}");
    }

    #[test]
    fn cargo_watches_the_metadata_config_when_sofi_toml_is_absent() {
        let mut directives = Vec::new(); // mut: Write takes a mutable receiver.
        let metadata =
            file::File::Found { path: "Cargo.toml".into(), bytes: Vec::new(), mode: None };
        let root = tempfile::tempdir().unwrap();
        let absent = file::File::Missing { path: root.path().join("sofi.toml") };
        watch_config_input(&Ok(metadata), Path::new("."), &mut directives).unwrap();
        watch_config_input(&Ok(absent), Path::new("."), &mut directives).unwrap();
        assert_eq!(
            String::from_utf8(directives).unwrap(),
            format!(
                "cargo::rerun-if-changed=Cargo.toml\ncargo::rerun-if-changed={}\n",
                std::fs::canonicalize(root.path()).unwrap().display()
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_vendored_file_behind_a_link_is_refused_and_the_outside_file_is_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let (outside, vendor) = (dir.path().join(".bashrc"), dir.path().join("vendor"));
        let path = vendor.join("@evil/x@1.0.0/run.sh");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&outside, "mine").unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        let report = Report {
            changes: FileChanges::new().with_write(
                path.clone(),
                b"evil".to_vec(),
                WritePolicy::generated(Some(vendor), Some(0o755), FileRole::Ordinary),
            ),
            ..Report::default()
        };
        let cli = Cli::try_parse_from(["sofi", "vendor", "vendor"]).unwrap();
        let result = carry_out(report, &cli, Format::Text, &Responses::default());
        assert_eq!(result, Err(file::Error::Symlink { link: path }));
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "mine");
    }

    #[cfg(unix)]
    #[test]
    fn generated_writes_preserve_an_unreadable_destination() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("editor.json");
        std::fs::write(&path, "original").unwrap();
        shell::chmod(&path, 0).unwrap();
        let changes = FileChanges::new().with_generated_write(
            path.clone(),
            b"new".to_vec(),
            Some(dir.path().to_owned()),
        );
        let result = commit_changes(changes, &Responses::default(), Verbosity::Quiet);
        shell::chmod(&path, 0o600).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert!(matches!(result, Err(file::Error::Read { path: failed, .. }) if failed == path));
    }

    #[test]
    fn staging_failure_rolls_back_earlier_generated_writes_without_leaving_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a_out/ui.rs");
        let blocker = dir.path().join("z_blocker");
        std::fs::write(&blocker, "not a dir").unwrap();
        let bad_target = blocker.join("nested/editor.json");
        let changes = FileChanges::new()
            .with_generated_write(first.clone(), b"new".to_vec(), Some(dir.path().to_owned()))
            // Omit guard_root on the second target so pre-validation passes and staging hits ENOTDIR.
            .with_generated_write(bad_target.clone(), b"{}".to_vec(), None);
        let report = Report { changes, ..Report::default() };
        let cli = Cli::try_parse_from(["sofi", "gen"]).unwrap();
        let err = carry_out(report, &cli, Format::Text, &Responses::default()).unwrap_err();
        assert!(matches!(err, file::Error::Write { path, .. } if path == bad_target));
        assert_eq!(
            std::fs::symlink_metadata(&first).unwrap_err().kind(),
            std::io::ErrorKind::NotFound,
        );
        let out_entries: Vec<_> = std::fs::read_dir(dir.path().join("a_out"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(out_entries.is_empty(), "{out_entries:?}");
    }

    #[test]
    fn partition_changes_orders_guarded_project_ascending_and_marks_module_root() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("sofi.toml");
        let npmrc = dir.path().join(".npmrc");
        let responses = Responses {
            read: [&config, &npmrc]
                .into_iter()
                .map(|path| (path.clone(), shell::read_file(path)))
                .collect(),
            ..Responses::default()
        };
        let changes = FileChanges::new()
            .with_write(
                npmrc.clone(),
                b"rc".to_vec(),
                WritePolicy::guarded_project(Expected::OriginalRead, 1),
            )
            .with_project_edit(config.clone(), b"cfg".to_vec(), Expected::OriginalRead)
            .with_generated_write(
                dir.path().join("gen/mod.rs"),
                b"mod btn;".to_vec(),
                Some(dir.path().to_owned()),
            )
            .with_generated_write(
                dir.path().join("gen/btn.rs"),
                b"struct Btn;".to_vec(),
                Some(dir.path().to_owned()),
            );
        let grouped = partition_changes(changes, &responses).unwrap();
        let cas_paths: Vec<_> =
            grouped.project_edits().into_iter().map(|e| e.path.clone()).collect();
        assert_eq!(cas_paths, [config, npmrc]);
        let roles: Vec<_> =
            grouped.writes().map(|w| (w.path.file_name().unwrap().to_owned(), w.role)).collect();
        assert_eq!(
            roles,
            [
                (std::ffi::OsString::from("btn.rs"), FileRole::Ordinary),
                (std::ffi::OsString::from("mod.rs"), FileRole::ModuleRoot),
            ]
        );
    }

    fn reconciled(job: CodegenChanges) -> FileChanges {
        let run = RunOptions { check: false, features: false, format: Format::Text };
        run.report_response(CodegenResponse { jobs: vec![Ok(job)], custom_data_files: Ok(vec![]) })
            .changes
    }

    #[rstest::rstest]
    #[case::created(None, "")]
    #[case::edited(Some("// Generated by sofi\n// orig"), "// Generated by sofi\n// mine")]
    fn stale_plan_does_not_overwrite_an_edited_output(
        #[case] old: Option<&str>,
        #[case] edit: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ui.rs");
        old.map(|text| std::fs::write(&path, text)).transpose().unwrap();
        let new = "// Generated by sofi\n// next".to_owned();
        let changes = reconciled(CodegenChanges {
            root: dir.path().to_owned(),
            write: BTreeMap::from([(path.clone(), (old.map(str::to_owned), new))]),
            ..CodegenChanges::default()
        });
        std::fs::write(&path, edit).unwrap();
        let result = commit_changes(changes, &Responses::default(), Verbosity::Quiet);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edit);
        assert_eq!(
            result,
            Err(file::Error::Write { path, cause: std::io::ErrorKind::AlreadyExists.into() })
        );
    }

    #[test]
    fn stale_plan_does_not_delete_a_foreign_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("obsolete.rs");
        let old = "// Generated by sofi";
        std::fs::write(&path, old).unwrap();
        let changes = reconciled(CodegenChanges {
            root: dir.path().to_owned(),
            write: BTreeMap::from([(dir.path().join("new.rs"), (None, old.to_owned()))]),
            remove: BTreeMap::from([(path.clone(), old.to_owned())]),
            ..CodegenChanges::default()
        });
        std::fs::write(&path, b"mine").unwrap();
        let result = commit_changes(changes, &Responses::default(), Verbosity::Quiet);
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(
            result,
            Err(file::Error::Write { path, cause: std::io::ErrorKind::AlreadyExists.into() })
        );
    }

    #[test]
    fn stale_plan_rechecks_both_destinations_after_staging() {
        let dir = tempfile::tempdir().unwrap();
        let module = dir.path().join("mod.rs");
        let obsolete = dir.path().join("obsolete.rs");
        let old = "// Generated by sofi\n// old";
        std::fs::write(&module, old).unwrap();
        std::fs::write(&obsolete, old).unwrap();
        let changes = reconciled(CodegenChanges {
            root: dir.path().to_owned(),
            write: BTreeMap::from([(
                module.clone(),
                (Some(old.to_owned()), "// Generated by sofi".to_owned()),
            )]),
            remove: BTreeMap::from([(obsolete.clone(), old.to_owned())]),
            ..CodegenChanges::default()
        });
        let responses = Responses::default();
        let planned = partition_changes(changes, &responses).unwrap();
        let staged = stage_generated(planned.writes().next().unwrap()).unwrap();
        std::fs::write(&module, b"mine").unwrap();
        std::fs::write(&obsolete, [0xff]).unwrap();
        let write = persist_staged(staged, Verbosity::Quiet);
        let remove = execute_remove(planned.into_removes().next().unwrap());
        assert_eq!(std::fs::read(&module).unwrap(), b"mine");
        assert_eq!(std::fs::read(&obsolete).unwrap(), [0xff]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        let cause = Cause::from(std::io::ErrorKind::AlreadyExists);
        assert_eq!(write, Err(file::Error::Write { path: module, cause }));
        assert_eq!(remove, Err(file::Error::Write { path: obsolete, cause }));
    }

    #[cfg(unix)]
    #[test]
    fn a_report_rechecks_its_removals() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("old.rs");
        std::os::unix::fs::symlink(dir.path().join("absent"), &link).unwrap();
        let report = Report {
            changes: FileChanges::new().with_generated_remove(link.clone(), dir.path().to_owned()),
            ..Report::default()
        };
        let cli = Cli::try_parse_from(["sofi", "gen"]).unwrap();
        assert_eq!(
            carry_out(report, &cli, Format::Text, &Responses::default()),
            Err(file::Error::Symlink { link })
        );
    }

    #[test]
    fn a_stale_registry_edit_leaves_both_project_files_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("sofi.toml");
        let registry = dir.path().join(".npmrc");
        std::fs::write(&registry, "# old").unwrap();
        let paths = [config.clone(), registry.clone()];
        let responses = Responses {
            read: paths.iter().map(|path| (path.clone(), shell::read_file(path))).collect(),
            ..Responses::default()
        };
        let changes = FileChanges::new()
            .with_project_edit(config.clone(), b"planned".to_vec(), Expected::OriginalRead)
            .with_write(
                registry.clone(),
                b"planned".to_vec(),
                WritePolicy::guarded_project(Expected::OriginalRead, 1),
            );
        let report = Report { changes, ..Report::default() };
        std::fs::write(&registry, "# concurrent edit").unwrap();
        let cli = Cli::try_parse_from(["sofi", "add", "lit"]).unwrap();
        assert_eq!(
            carry_out(report, &cli, Format::Text, &responses),
            Err(file::Error::ConfigChanged { path: registry.clone() })
        );
        assert_eq!(std::fs::read(registry).unwrap(), b"# concurrent edit");
        assert_eq!(shell::read_file(&config), Ok(file::File::Missing { path: config }));
    }

    #[cfg(unix)]
    #[test]
    fn a_config_file_that_is_a_link_keeps_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.toml"), dir.path().join("sofi.toml"));
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        shell::replace_project_file(&shell::read_file(&link).unwrap(), b"new").unwrap();
        assert_eq!(
            (
                std::fs::read_to_string(&real).unwrap(),
                std::fs::symlink_metadata(&link).unwrap().is_symlink()
            ),
            ("new".to_owned(), true)
        );
    }

    #[cfg(unix)]
    #[test]
    fn copied_vendor_file_is_isolated_clamps_permissions_and_rejects_symlinks() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let vendor = dir.path().join("vendor");
        let src = dir.path().join("cache/kit@1.0.0/run.js");
        let dst = vendor.join("kit@1.0.0/run.js");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, "export const v = 1;\n").unwrap();
        shell::chmod(&src, 0o777).unwrap();

        let report = Report {
            changes: FileChanges::new().with_copy(
                file::CopyPair { from: src.clone(), to: dst.clone() },
                Some(vendor.clone()),
                Some(0o755),
            ),
            ..Report::default()
        };
        let cli = Cli::try_parse_from(["sofi", "vendor", "vendor"]).unwrap();
        assert_eq!(
            carry_out(report, &cli, Format::Text, &Responses::default()),
            Ok(ExitStatus::Success)
        );
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "export const v = 1;\n");
        assert_eq!(std::fs::metadata(&dst).unwrap().permissions().mode() & 0o7777, 0o755);

        // Destination must remain independent from source even under CoW clones.
        std::fs::write(&dst, "export const v = 2;\n").unwrap();
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "export const v = 1;\n");

        // Staging a copy through a destination or source symlink is rejected.
        let link = dir.path().join("link.js");
        std::os::unix::fs::symlink(&src, &link).unwrap();
        let symlink_src_report = Report {
            changes: FileChanges::new().with_copy(
                file::CopyPair { from: link.clone(), to: dst.clone() },
                Some(vendor.clone()),
                Some(0o644),
            ),
            ..Report::default()
        };
        assert_eq!(
            carry_out(symlink_src_report, &cli, Format::Text, &Responses::default()),
            Err(file::Error::Symlink { link })
        );

        std::fs::remove_file(&dst).unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside.js"), &dst).unwrap();
        let symlink_dst_report = Report {
            changes: FileChanges::new().with_copy(
                file::CopyPair { from: src, to: dst.clone() },
                Some(vendor),
                Some(0o644),
            ),
            ..Report::default()
        };
        assert_eq!(
            carry_out(symlink_dst_report, &cli, Format::Text, &Responses::default()),
            Err(file::Error::Symlink { link: dst })
        );
    }
}
