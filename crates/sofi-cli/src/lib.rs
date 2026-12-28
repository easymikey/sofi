//! Configured code generation for Cargo build scripts and the `sofi` CLI.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

use std::{
    collections::BTreeMap,
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
};

mod build;
pub mod cli;
mod color;
mod css;
mod error;
mod explain;
mod generate;
mod presentation;
mod progress;
mod render;
mod shell;
mod starter;
mod terminal;
mod vendor_exec;

pub use cli::{Cli, Subcommand};
pub use render::PlanDiagnostic;

use clap::{
    FromArgMatches as _,
    error::{ContextKind, ContextValue, ErrorKind},
};
use clap_complete::Shell;
use sofi::Cache;
use sofi_core::{
    Request, Requests, Responses, Round,
    advisory::AdvisoryRecord,
    cli as input,
    codegen::{GlobProblem, RuleError},
    config::AssetPathError,
    diagnostics::Diagnostic as _,
    event::{Event, Verbosity},
    exchange::{CodegenRequest, PackumentMap, PackumentResponse, Registry},
    execute,
    fetch::{self, RegistryError, TarballChangePolicy},
    file::{self, Dir},
    package_name::{PackageId, PackageName},
    range::ParseError,
    report::ExitStatus,
};

use crate::{
    cli::RegistryCommand,
    color::ColorChoice,
    presentation::Presentation,
    shell::{
        filesystem, generation,
        http::{self, HttpPool},
        listing, registry,
    },
};

fn binary_command() -> clap::Command {
    cli::binary_command().version(env!("CARGO_PKG_VERSION"))
}

/// Runs the command with the arguments of this process.
///
/// # Examples
///
/// ```no_run
/// fn main() -> std::process::ExitCode { sofi_cli::command() }
/// ```
pub fn command() -> ExitCode {
    let mut matches = match cli::with_root_help(binary_command()).try_get_matches() {
        Ok(matches) => matches,
        Err(error) => return print_clap(error),
    };
    let output = terminal::detect(&matches);
    if let Some(args) = matches.subcommand_matches("explain") {
        return explain::run(args);
    }
    let cli = match Cli::from_arg_matches_mut(&mut matches) {
        Ok(cli) => cli,
        Err(error) => return print_clap(error.format(&mut binary_command())),
    };
    match &cli.command {
        Subcommand::Css(args) => css::run(args),
        Subcommand::Build(args) => build::run(args, output),
        Subcommand::New { name } if cli.quiet => {
            write_out(starter::run(name, starter::StarterOutput::Quiet))
        }
        Subcommand::New { name } => write_out(starter::run(name, starter::StarterOutput::Summary)),
        Subcommand::Generate(args) => {
            run_generate(&cli, input::Generate::from(args.as_ref().clone()), output)
        }
        Subcommand::Completions(args) => write_out(Ok(completion_script(args.shell))),
        Subcommand::Man(args) => write_out(match &args.dir {
            Some(dir) => man_pages(dir),
            None => man_page(args.command.as_deref()),
        }),
        Subcommand::Add(args) => {
            run_plan(&cli, output, args.cache.as_deref(), &input::Add::from(args.clone()))
        }
        Subcommand::Diff(args) => run_plan(&cli, output, None, &input::Diff::from(args.clone())),
        Subcommand::Fetch(args) => {
            run_plan(&cli, output, args.cache.as_deref(), &input::Fetch::from(args.clone()))
        }
        Subcommand::Init(args) => {
            run_plan(&cli, output, args.cache.as_deref(), &input::Init::from(args.clone()))
        }
        Subcommand::Remove(args) => {
            run_plan(&cli, output, None, &input::Remove::from(args.clone()))
        }
        Subcommand::Update(args) => {
            run_plan(&cli, output, args.cache.as_deref(), &input::Update::from(args.clone()))
        }
        Subcommand::Vendor(args) => {
            run_plan(&cli, output, args.cache.as_deref(), &input::Vendor::from(args.clone()))
        }
        Subcommand::Sync(args) => {
            run_plan(&cli, output, args.cache.as_deref(), &input::Sync::from(args.clone()))
        }
        Subcommand::Why(args) => run_plan(&cli, output, None, &input::Why::from(args.clone())),
        Subcommand::Outdated(args) => {
            run_plan(&cli, output, None, &input::Outdated::from(args.clone()))
        }
        Subcommand::Pins(args) => run_plan(&cli, output, None, &input::Pins::from(args.clone())),
        Subcommand::Audit(args) => run_plan(&cli, output, None, &input::Audit::from(args.clone())),
        Subcommand::Prune(args) => run_plan(&cli, output, None, &input::Prune::from(args.clone())),
        Subcommand::Lint(args) => {
            run_plan(&cli, output, args.cache.as_deref(), &input::Lint::from(args.clone()))
        }
        Subcommand::Registry(RegistryCommand::Set(args)) => {
            run_plan(&cli, output, None, &input::RegistrySet::from(args.clone()))
        }
        Subcommand::Registry(RegistryCommand::Default(args)) => {
            run_plan(&cli, output, None, &input::RegistryDefault::from(args.clone()))
        }
        Subcommand::Registry(RegistryCommand::Add(args)) => {
            run_plan(&cli, output, None, &input::RegistryAdd::from(args.clone()))
        }
    }
}

/// Generates the libraries configured in `sofi.toml` into Cargo's `OUT_DIR` using the local cache.
///
/// # Errors
///
/// Returns a diagnostic when the configuration, pinned packages, manifests, or outputs fail.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> miette::Result<()> {
/// sofi_cli::build()?;
/// # Ok(())
/// # }
/// ```
pub fn build() -> miette::Result<()> {
    let command = input::Generate::default();
    let cache = Cache::user();
    let http = HttpPool::new();
    let env = ShellEnv {
        cache: cache.as_ref(),
        http: &http,
        output: Presentation::Text(ColorChoice::Never),
    };
    let mut responses = Responses {
        registry_credentials: filesystem::read_registry_credentials(),
        ..Responses::default()
    };
    let mut round = execute(command.clone(), &responses, Verbosity::Normal);
    while let Round::Requests { requests, .. } = round {
        responses = match sole_codegen_request(&requests) {
            Some(job) => return run_build_codegen(job, env.cache, &responses),
            None => fulfil_requests(requests, env, responses)?,
        };
        round = execute(command.clone(), &responses, Verbosity::Normal);
    }
    if let Round::Done { result: Err(error), .. } = round {
        return Err(render::build_report(*error));
    }
    Err(miette::miette!(code = "SOFI0003", "the configuration produced no generation request"))
}

fn report_fetch_metadata_error(output: Presentation, error: &registry::MetadataError) -> ExitCode {
    terminal::diagnostic(output, error);
    ExitCode::from(ExitStatus::Error)
}

pub(crate) fn fetch_for_build(workspace: &Path, output: Presentation) -> Result<(), ExitCode> {
    let config = sofi::cli_files::preferred_config_path(workspace);
    let command = input::Fetch { manifest: None, config, cache: None };
    let cache = Cache::user();
    let http = HttpPool::new();
    let env = ShellEnv {
        output: Presentation::Text(ColorChoice::Never),
        cache: cache.as_ref(),
        http: &http,
    };
    let mut responses = Responses {
        registry_credentials: filesystem::read_registry_credentials(),
        ..Responses::default()
    };
    let result = loop {
        let requests = match execute(command.clone(), &responses, Verbosity::Quiet) {
            Round::Requests { requests, .. } => requests,
            Round::Done { result, .. } => break result,
        };
        responses = fulfil_requests(requests, env, responses)
            .map_err(|error| report_fetch_metadata_error(output, &error))?;
    };
    if let Err(error) = result {
        terminal::failure(output, *error);
        return Err(ExitCode::from(ExitStatus::Error));
    }
    Ok(())
}

fn sole_codegen_request(requests: &Requests) -> Option<&CodegenRequest> {
    if requests.len() != 1 {
        return None;
    }
    match requests.first()? {
        Request::Generate(request) => Some(request),
        Request::SofiVersion
        | Request::Read(_)
        | Request::CopyCheck(_)
        | Request::List(_)
        | Request::Packument { .. }
        | Request::Advisories { .. }
        | Request::Fetch { .. }
        | Request::Cached(_)
        | Request::CompareManifests(_)
        | Request::Lint(_)
        | Request::Vendor(_) => None,
    }
}

fn watch_config_input(
    input: &Result<file::File, file::Error>,
    out_dir: &Path,
    stdout: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let watch_path = match input {
        Ok(file::File::Found { path, .. }) => path.clone(),
        Ok(file::File::Missing { path }) if path.ends_with("sofi.toml") => {
            sofi::absent_watch_path(path, out_dir)?
        }
        _ => return Ok(()),
    };
    let path = watch_path.display().to_string();
    if path.contains(['\r', '\n']) {
        writeln!(stdout, "cargo::warning=not watched, the path has a line break: {path:?}")
    } else {
        writeln!(stdout, "cargo::rerun-if-changed={path}")
    }
}

fn run_build_codegen(
    request: &CodegenRequest,
    cache: Option<&Cache>,
    responses: &Responses,
) -> miette::Result<()> {
    let mut stdout = std::io::stdout().lock(); // mut: Write takes a mutable receiver.
    ["XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"]
        .into_iter()
        .try_for_each(|name| writeln!(stdout, "cargo::rerun-if-env-changed={name}"))
        .map_err(error::BuildOutput)?;
    let out_dir = std::env::var_os("OUT_DIR")
        .ok_or_else(|| miette::miette!(code = "SOFI0507", "OUT_DIR is not set"))?;
    responses
        .read
        .values()
        .try_for_each(|input| watch_config_input(input, Path::new(&out_dir), &mut stdout))
        .map_err(error::BuildOutput)?;
    drop(stdout);
    let jobs = generate::configured::jobs(request, cache).map_err(error::JobErrors)?;
    let codegen: sofi::Codegen =
        jobs.iter().map(|(_, job)| job.plan_at(job.output().root())).collect();
    codegen.run().map_err(|errors| render::generation_report(&errors))
}

fn run_generate(cli: &Cli, args: input::Generate, output: Presentation) -> ExitCode {
    if args.uses_config_jobs() {
        return run_plan(cli, output, args.cache.as_deref(), &args);
    }
    let format = args.format;
    let report = terminal::during(output, "Generating", || generate::plan_flags(args));
    ExitCode::from(terminal::apply_report(
        report,
        cli,
        output.for_format(format),
        &Responses::default(),
    ))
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

fn redact_url(error: &mut clap::Error, key: ContextKind) {
    let Some(ContextValue::String(value)) = error.get(key) else { return };
    let redacted = safe_argument(value);
    if redacted == value {
        return;
    }
    let safe = redacted.to_owned();
    // Clap also prints the source, which can independently echo the value
    // (for example RuleError::NotARule). Keep the context but not that source.
    if std::error::Error::source(error).is_some() && key == ContextKind::InvalidValue {
        let mut sanitized = clap::Error::new(error.kind()).with_cmd(&binary_command());
        error.context().for_each(|(kind, context)| drop(sanitized.insert(kind, context.clone())));
        *error = sanitized;
    }
    drop(error.insert(key, ContextValue::String(safe)));
    // Clap can also repeat the rejected option in a preformatted tip.
    drop(error.remove(ContextKind::Suggested));
}

// Clap preserves FromStr failures as sources. Custom parsers that must hide the
// original input instead attach the code to their preformatted error.
fn clap_code(error: &clap::Error) -> &'static str {
    if let Some(ContextValue::String(code)) = error.get(ContextKind::Custom)
        && let Some(entry) = sofi_core::diagnostics::lookup(code)
    {
        return entry.code;
    }
    if let Some(code) = std::error::Error::source(error).and_then(argument_code) {
        return code;
    }
    if matches!(error.kind(), ErrorKind::Io | ErrorKind::Format) { "SOFI0003" } else { "SOFI0001" }
}

fn argument_code(source: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
    source
        .downcast_ref::<GlobProblem>()
        .map(GlobProblem::diagnostic_code)
        .or_else(|| source.downcast_ref::<RuleError>().map(RuleError::diagnostic_code))
        .or_else(|| source.downcast_ref::<ParseError>()?.code())
        .or_else(|| source.downcast_ref::<AssetPathError>()?.code())
}

fn print_clap(mut error: clap::Error) -> ExitCode {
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

fn completion_script(shell: Shell) -> Vec<u8> {
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut binary_command(), "sofi", &mut script);
    if shell == Shell::Bash {
        [script.as_slice(), include_bytes!("manifest-completion.bash")].concat()
    } else {
        script
    }
}

fn man_page(name: Option<&str>) -> Result<Vec<u8>, clap::Error> {
    let mut top = binary_command();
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
    let mut page = Vec::new();
    clap_mangen::Man::new(command)
        .render(&mut page)
        .map_err(|error| clap::Error::raw(ErrorKind::Io, format!("{error}\n")))?;
    Ok(page)
}

fn man_pages(dir: &Path) -> Result<Vec<u8>, clap::Error> {
    std::fs::create_dir_all(dir)
        .and_then(|()| clap_mangen::generate_to(binary_command(), dir))
        .map(|()| Vec::new())
        .map_err(|error| clap::Error::raw(ErrorKind::Io, format!("{error}\n")))
}

fn run_plan(
    cli: &Cli,
    output: Presentation,
    cache: Option<&Path>,
    command: &(impl sofi_core::Command + Clone),
) -> ExitCode {
    let verbosity = Verbosity::from((cli.quiet, cli.verbose));
    let cache = cache.map(Cache::new).or_else(Cache::user);
    let replay = |responses: &Responses| execute(command.clone(), responses, verbosity);
    let status = drive(cli, output, cache.as_ref(), replay).unwrap_or_else(|error| {
        terminal::diagnostic(output, &error);
        ExitStatus::Error
    });
    ExitCode::from(status)
}

/// Drives the plan iteratively so new requests do not grow the stack.
fn drive(
    cli: &Cli,
    output: Presentation,
    cache: Option<&Cache>,
    replay: impl Fn(&Responses) -> Round,
) -> Result<ExitStatus, registry::MetadataError> {
    let http = HttpPool::new();
    let env = ShellEnv { cache, http: &http, output };
    let mut responses = Responses {
        registry_credentials: filesystem::read_registry_credentials(),
        ..Responses::default()
    };
    let mut printed = 0;
    let (result, format, events) = loop {
        let (requests, events) = match replay(&responses) {
            Round::Requests { requests, events } => (requests, events),
            Round::Done { result, format, events } => break (result, format, events),
        };
        print_events(output, &events, printed);
        printed = events.len();
        responses = fulfil_requests(requests, env, responses)?;
    };
    let output = output.for_format(format);
    print_events(output, &events, printed);
    Ok(match result {
        Ok(report) => terminal::apply_report(report, cli, output, &responses),
        Err(error) => terminal::failure(output, *error),
    })
}

// Each round replays earlier events. Print only the new suffix.
fn print_events(output: Presentation, events: &[Event], printed: usize) {
    for event in events.iter().skip(printed) {
        terminal::event(output, event);
    }
}

/// Adds one response to the map for its request kind.
fn with_response<K: Ord, V>(mut map: BTreeMap<K, V>, key: K, response: V) -> BTreeMap<K, V> {
    map.entry(key).insert_entry(response);
    map
}

#[derive(Clone, Copy)]
struct ShellEnv<'a> {
    output: Presentation,
    cache: Option<&'a Cache>,
    http: &'a HttpPool,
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

type IndexedReply = (usize, Result<NetResponse, registry::MetadataError>);

struct NetBatch<'a> {
    requests: &'a [NetRequest],
    next_index: AtomicUsize,
    env: ShellEnv<'a>,
    packuments: &'a PackumentMap,
}

fn run_net_worker(batch: &NetBatch<'_>) -> Vec<IndexedReply> {
    std::iter::from_fn(|| run_next_net_request(batch)).collect()
}

fn run_next_net_request(batch: &NetBatch<'_>) -> Option<IndexedReply> {
    let index = batch.next_index.fetch_add(1, Ordering::Relaxed);
    let request = batch.requests.get(index)?;
    Some((index, run_net_request(request, batch.env, batch.packuments)))
}

fn spawn_net_worker<'scope>(
    batch: &'scope NetBatch<'scope>,
    scope: &'scope std::thread::Scope<'scope, '_>,
) -> std::thread::ScopedJoinHandle<'scope, Vec<IndexedReply>> {
    scope.spawn(|| run_net_worker(batch))
}

fn join_net_worker(
    handle: std::thread::ScopedJoinHandle<'_, Vec<IndexedReply>>,
) -> Vec<IndexedReply> {
    handle.join().unwrap_or_else(|err| std::panic::resume_unwind(err))
}

fn fulfil_requests(
    requests: Requests,
    env: ShellEnv<'_>,
    mut responses: Responses,
) -> Result<Responses, registry::MetadataError> {
    let network_requests: Vec<_> = requests
        .into_iter()
        .filter_map(|request| fulfil_local_or_defer(request, env, &mut responses))
        .collect();
    if network_requests.is_empty() {
        return Ok(responses);
    }
    terminal::during(env.output, "Fetching", || {
        fulfil_net_requests(&network_requests, env, responses)
    })
}

/// Records local responses immediately and defers network requests to the parallel batch.
fn fulfil_local_or_defer(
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
            let file = filesystem::read_file(&path);
            responses.read.entry(path).insert_entry(file);
        }
        Request::CopyCheck(pair) => {
            let status = filesystem::check_copy(&pair);
            responses.copy_check.entry(pair).insert_entry(status);
        }
        Request::List(dir) => {
            let files = list_directory(&dir);
            responses.list.entry(dir).insert_entry(files);
        }
        Request::Cached(key) => {
            let location = registry::in_cache(env.cache, &key);
            responses.cached.entry(key).insert_entry(location);
        }
        Request::CompareManifests(comparison) => {
            let diff = generation::compare_manifests(env.cache, &comparison);
            responses.manifest_diffs.entry(comparison).insert_entry(diff);
        }
        Request::Lint(lint) => {
            let findings = generation::lint_markup(env.cache, &lint);
            responses.lint.entry(lint).insert_entry(findings);
        }
        Request::Generate(codegen) => {
            let plan = || generate::configured::plan(&codegen, env.cache);
            let response = terminal::during(env.output, "Generating", plan);
            responses.generate.entry(*codegen).insert_entry(response);
        }
        Request::Vendor(vendor) => {
            let response = vendor_exec::plan(&vendor, env.cache);
            responses.vendor.entry(*vendor).insert_entry(response);
        }
    }
    None
}

fn run_net_request(
    request: &NetRequest,
    env: ShellEnv<'_>,
    packuments: &PackumentMap,
) -> Result<NetResponse, registry::MetadataError> {
    Ok(match request {
        NetRequest::Packument { name, registry } => {
            let response = http::fetch_packument(env.http, name, registry);
            NetResponse::Packument((name.clone(), registry.clone()), response)
        }
        NetRequest::Advisories { id, registry } => {
            let advisories = http::fetch_advisories(env.http, id, registry);
            NetResponse::Advisories((id.clone(), registry.clone()), advisories)
        }
        NetRequest::Fetch { package, tarball_change_policy } => {
            let outcome = match registry::fetch(env.http, env.cache, package, packuments) {
                Ok(stored) => Ok(stored.classify()?),
                Err(error) => Err(error),
            };
            NetResponse::Fetch(((**package).clone(), *tarball_change_policy), outcome)
        }
    })
}

fn record_net_response(responses: Responses, reply: NetResponse) -> Responses {
    match reply {
        NetResponse::Packument(key, response) => {
            Responses { packument: with_response(responses.packument, key, response), ..responses }
        }
        NetResponse::Advisories(key, advisories) => Responses {
            advisories: with_response(responses.advisories, key, advisories),
            ..responses
        },
        NetResponse::Fetch(key, outcome) => {
            Responses { fetch: with_response(responses.fetch, key, outcome), ..responses }
        }
    }
}

fn fulfil_net_requests(
    requests: &[NetRequest],
    env: ShellEnv<'_>,
    responses: Responses,
) -> Result<Responses, registry::MetadataError> {
    if let [single] = requests {
        let reply = run_net_request(single, env, &responses.packument)?;
        return Ok(record_net_response(responses, reply));
    }
    if requests.is_empty() {
        return Ok(responses);
    }
    let batch = NetBatch {
        requests,
        next_index: AtomicUsize::new(0),
        env,
        packuments: &responses.packument,
    };
    let mut indexed_responses = std::thread::scope(|scope| {
        let handles: Vec<_> =
            (0..requests.len().min(4)).map(|_| spawn_net_worker(&batch, scope)).collect();
        handles.into_iter().flat_map(join_net_worker).collect::<Vec<_>>()
    });
    indexed_responses.sort_by_key(|(index, _)| *index);
    indexed_responses
        .into_iter()
        .try_fold(responses, |acc, (_, reply)| Ok(record_net_response(acc, reply?)))
}

/// Lists the requested package or destination with the plan's resolved output directory.
fn list_directory(dir: &Dir) -> Result<(PathBuf, Vec<PathBuf>), file::Error> {
    let (path, files) = match dir {
        Dir::Folder(path) => (path, listing::package_files(path, None, None)?),
        Dir::VendorSource { root, out, files } => {
            (root, listing::package_files(root, Some(out), files.as_deref())?)
        }
        Dir::VendorDestination { root, out } => (root, listing::vendored_files(root, out)?),
        Dir::Cached(id) => return Err(file::Error::Uncached(id.clone())),
    };
    Ok((path.clone(), files))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sofi_core::{error::Error, file};

    use crate::{build, clap_code, watch_config_input};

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
        assert!(
            matches!(
                report.downcast_ref::<crate::PlanDiagnostic>().map(crate::PlanDiagnostic::error),
                Some(Error::Command(_))
            ),
            "{report:?}"
        );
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
}
