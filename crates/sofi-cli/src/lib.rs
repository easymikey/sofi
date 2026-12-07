//! Configured code generation for Cargo build scripts and the `sofi` command.
//!
//! Add `sofi = { package = "sofi-cli", version = "0.1" }` under
//! `[build-dependencies]`, then call `sofi::build()` in `build.rs`.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

use std::{
    collections::BTreeMap,
    io::Write as _,
    ops::ControlFlow,
    path::{Path, PathBuf},
    process::ExitCode,
};

mod error;
mod generate;
mod render;
mod shell;

use clap::{CommandFactory as _, Parser as _, error::ErrorKind};
use clap_complete::Shell;
use sofi::Cache;
use sofi_core::{
    Cli, Request, Responses, Round, Subcommand,
    error::Error,
    event::{Event, Verbosity},
    execute,
    file::{self, Cause, Dir},
    report::{ExitStatus, Format, Report},
};

/// Runs the command with the arguments of this process.
///
/// # Examples
///
/// ```no_run
/// fn main() -> std::process::ExitCode { sofi_cli::command() }
/// ```
pub fn command() -> ExitCode {
    let cli = Cli::parse();
    match &cli.command {
        Subcommand::Generate(args) => match generate::generate_from_flags(args) {
            Some(outcome) => {
                print(&outcome.report);
                ExitCode::from(outcome.status)
            }
            None => ExitCode::from(run(&cli)),
        },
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
    use miette::IntoDiagnostic as _;
    let cli = Cli::try_parse_from(["sofi", "gen"]).into_diagnostic()?;
    let cache = cache_of(&cli);
    std::iter::repeat(())
        .try_fold(Responses::default(), |responses, ()| {
            build_round(&cli, cache.as_ref(), responses)
        })
        .break_value()
        .unwrap_or_else(|| Err(miette::miette!("generation stopped")))
}

fn build_round(
    cli: &Cli,
    cache: Option<&Cache>,
    responses: Responses,
) -> ControlFlow<miette::Result<()>, Responses> {
    match execute(cli.clone(), &responses) {
        Some(Round::Requests { request: Request::Generate(request), .. }) => {
            ControlFlow::Break(build_jobs(&request, cache, &responses))
        }
        Some(Round::Requests { request, .. }) => {
            ControlFlow::Continue(fulfil(request, cli, cache, responses))
        }
        Some(Round::Done { result: Err(error), .. }) => {
            ControlFlow::Break(Err(miette::Report::new(*error)))
        }
        Some(Round::Done { result: Ok(_), .. }) | None => ControlFlow::Break(Err(miette::miette!(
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
            sofi::__private::absent_watch_path(path, out)?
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
    use miette::IntoDiagnostic as _;
    let mut stdout = std::io::stdout().lock(); // mut: Write takes a mutable receiver.
    ["XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"]
        .into_iter()
        .try_for_each(|name| writeln!(stdout, "cargo::rerun-if-env-changed={name}"))
        .into_diagnostic()?;
    let out = std::env::var_os("OUT_DIR").ok_or_else(|| miette::miette!("OUT_DIR is not set"))?;
    responses
        .read
        .values()
        .try_for_each(|input| watch_config_input(input, Path::new(&out), &mut stdout))
        .into_diagnostic()?;
    drop(stdout);
    let jobs = generate::configured::jobs(request, cache).map_err(error::JobErrors)?;
    let plan: sofi::Codegen =
        jobs.iter().map(|(_, job)| job.plan_at(job.output().root())).collect();
    plan.run().into_diagnostic()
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
fn print(report: &generate::report::Report) {
    // A closed stream only loses the notes, not the run.
    drop(report.stdout.iter().try_for_each(|line| writeln!(std::io::stdout(), "{line}")));
    drop(report.stderr.iter().try_for_each(|line| writeln!(std::io::stderr(), "{line}")));
}

/// The completion script of `shell`, built from the clap definitions.
fn completion_script(shell: Shell) -> Vec<u8> {
    let mut script = Vec::new(); // mut: clap_complete writes through `&mut`
    clap_complete::generate(shell, &mut Cli::command(), "sofi", &mut script);
    if shell == Shell::Bash {
        [script.as_slice(), include_bytes!("manifest-completion.bash")].concat()
    } else {
        script
    }
}

/// The roff page of the command `name` (a name or an alias), or of `sofi` when
/// there is none.
fn man_page(name: Option<&str>) -> Result<Vec<u8>, clap::Error> {
    let mut top = Cli::command(); // mut: `build` takes `&mut self`
    // `build` names the subcommands `sofi-gen`, as the page title wants.
    top.build();
    let command = match name {
        None => top,
        Some(name) => match top.find_subcommand(name).cloned() {
            Some(command) => command,
            None => {
                return Err(top.error(ErrorKind::InvalidSubcommand, format!("no command `{name}`")));
            }
        },
    };
    let mut page = Vec::new(); // mut: clap_mangen writes through `&mut`
    clap_mangen::Man::new(command)
        .render(&mut page)
        .map_err(|error| clap::Error::raw(ErrorKind::Io, error))?;
    Ok(page)
}

/// Writes the page of `sofi` and of each command into `dir`; nothing is left
/// to print.
fn man_pages(dir: &Path) -> Result<Vec<u8>, clap::Error> {
    std::fs::create_dir_all(dir)
        .and_then(|()| clap_mangen::generate_to(Cli::command(), dir))
        .map(|()| Vec::new())
        .map_err(|error| clap::Error::raw(ErrorKind::Io, error))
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
        Subcommand::Diff(_)
        | Subcommand::Lint(_)
        | Subcommand::Registry(_)
        | Subcommand::Remove(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_)
        | Subcommand::Completions(_)
        | Subcommand::Man(_) => None,
    };
    named.map(Cache::new).or_else(Cache::user)
}

/// Rounds until the plan is done; a round that stops at a request goes on with
/// the answer, so the rounds never nest: a plan of thousands of requests does
/// not grow the stack.
fn run_with_cache(cli: &Cli, cache: Option<&Cache>) -> ExitStatus {
    std::iter::repeat(())
        .try_fold((Responses::default(), 0), |state, ()| round(cli, cache, state))
        .break_value()
        // The rounds repeat for ever: only a `Break` ends them.
        .unwrap_or(ExitStatus::Error)
}

/// Plans over `responses`; `printed_events` events are out already, each round repeats
/// the ones of the rounds before it. Goes on with the answers to what it stops
/// at, or breaks with how the run ended.
fn round(
    cli: &Cli,
    cache: Option<&Cache>,
    (responses, printed_events): (Responses, usize),
) -> ControlFlow<ExitStatus, (Responses, usize)> {
    match execute(cli.clone(), &responses) {
        None => {
            // A command of the binary itself is never given to this loop.
            drop(writeln!(std::io::stderr(), "this command has no plan yet"));
            ControlFlow::Break(ExitStatus::Error)
        }
        Some(Round::Requests { request, events }) => {
            events.iter().skip(printed_events).for_each(print_event);
            ControlFlow::Continue((fulfil(request, cli, cache, responses), events.len()))
        }
        Some(Round::Done { result, format, events }) => {
            events.iter().skip(printed_events).for_each(print_event);
            ControlFlow::Break(finish_command(
                result.map(|report| carry_out(report, cli, format, &responses)),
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
#[expect(clippy::disallowed_methods, reason = "reuse the response map across requests")]
fn with<K: Ord, V>(mut map: BTreeMap<K, V>, key: K, value: V) -> BTreeMap<K, V> {
    drop(map.insert(key, value));
    map
}

/// Performs one shell request and records its response for the next round.
fn fulfil(request: Request, cli: &Cli, cache: Option<&Cache>, responses: Responses) -> Responses {
    let read_file = |files, path: PathBuf| {
        let file = shell::read_file(&path);
        with(files, path, file)
    };
    match request {
        Request::Read(path) => Responses { read: read_file(responses.read, path), ..responses },
        Request::Reads(paths) => {
            Responses { read: paths.into_iter().fold(responses.read, read_file), ..responses }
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
            let files = list_directory(&dir, cli);
            Responses { list: with(responses.list, dir, files), ..responses }
        }
        Request::Advisories { id, registry } => {
            let advisories = shell::advisories(&id, &registry);
            Responses {
                advisories: with(responses.advisories, (id, registry), advisories),
                ..responses
            }
        }
        Request::Fetch { package, tarball_change_policy } => {
            let result = shell::fetch(cache, &package);
            Responses {
                fetch: with(responses.fetch, (*package, tarball_change_policy), result),
                ..responses
            }
        }
        Request::Cached(key) => {
            let location = shell::in_cache(cache, &key);
            Responses { cached: with(responses.cached, key, location), ..responses }
        }
        Request::CompareManifests(comparison) => {
            let diff = shell::compare_manifests(cache, &comparison);
            Responses {
                manifest_diffs: with(responses.manifest_diffs, comparison, diff),
                ..responses
            }
        }
        Request::Lint(request) => {
            let findings = shell::lint_markup(&request);
            Responses { lint: with(responses.lint, request, findings), ..responses }
        }
        Request::Generate(request) => {
            let response = generate::configured::plan(&request, cache);
            Responses { generate: with(responses.generate, *request, response), ..responses }
        }
    }
}

/// The directory `cli` writes the files of a listed folder into.
fn vendor_output(cli: &Cli) -> Option<&Path> {
    let Subcommand::Vendor(vendor) = &cli.command else {
        return None;
    };
    Some(&vendor.dir)
}

/// Where `dir` is and the files under it; a folder never lists the directory
/// `cli` writes into. The plan asks for a package of the cache by its folder.
fn list_directory(dir: &Dir, cli: &Cli) -> Result<(PathBuf, Vec<PathBuf>), file::Error> {
    let (path, selected) = match dir {
        Dir::Folder(path) => (path, None),
        Dir::Bundle { root, files } => (root, Some(files.as_slice())),
        Dir::VendorDestination(path) => {
            return shell::list_vendored_files(path, vendor_output(cli).unwrap_or(path))
                .map(|files| (path.clone(), files));
        }
        Dir::Cached(id) => return Err(file::Error::Uncached(id.clone())),
    };
    let out = vendor_output(cli).and_then(|out| std::fs::canonicalize(out).ok());
    shell::list_package_files(path, out.as_deref(), selected).map(|files| (path.clone(), files))
}

/// A line of progress, for stderr.
fn print_event(event: &Event) {
    // A closed stream only loses the lines, not the run.
    drop(writeln!(std::io::stderr(), "{event}"));
}

/// Applies the config edit first, then the other files in path order, and prints the report.
fn carry_out(
    mut report: Report,
    cli: &Cli,
    format: Format,
    responses: &Responses,
) -> Result<ExitStatus, file::Error> {
    // `sofi gen` writes without a line per file, as it always has.
    let verbosity = matches!(cli.command, Subcommand::Generate(_))
        .then_some(Verbosity::Quiet)
        .unwrap_or_else(|| Verbosity::from((cli.quiet, cli.verbose)));
    let quiet_pins = cli.quiet
        && format == Format::Json
        && matches!(cli.command, Subcommand::Add(_) | Subcommand::Update(_));
    commit_project_edits(&mut report, responses, verbosity)?;
    let roots = report.generated_under;
    report.files.into_iter().try_for_each(|(path, file)| {
        let root = generated_root(&roots, &path);
        write(path, &file, root, verbosity)
    })?;
    report.removed.iter().try_for_each(|path| {
        let root = generated_root(&roots, path).ok_or_else(|| file::Error::Write {
            path: path.clone(),
            cause: Cause::from(std::io::ErrorKind::InvalidInput),
        })?;
        check_link(root, path)?;
        std::fs::remove_file(path)
            .map_err(|error| file::Error::Write { path: path.clone(), cause: Cause::from(&error) })
    })?;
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

/// Validate every planned edit before publishing any. This is not a transaction:
/// a late conflict or I/O error can leave earlier edits published.
fn commit_project_edits(
    report: &mut Report,
    responses: &Responses,
    verbosity: Verbosity,
) -> Result<(), file::Error> {
    let edits = report
        .project_edits
        .iter()
        .map(|(path, expected)| {
            let changed = || file::Error::ConfigChanged { path: path.clone() };
            let original =
                responses.read.get(path).ok_or_else(changed)?.as_ref().map_err(Clone::clone)?;
            shell::check_project_edit(path, *expected, original)?;
            let (bytes, _) = report.files.remove(path).ok_or_else(changed)?;
            Ok((path, original, bytes))
        })
        .collect::<Result<Vec<_>, file::Error>>()?;
    edits.into_iter().try_for_each(|(path, original, bytes)| {
        shell::replace_project_file(original, &bytes)?
            .then(|| report_write(path.clone(), verbosity));
        Ok(())
    })
}

fn generated_root<'a>(roots: &'a [PathBuf], path: &Path) -> Option<&'a Path> {
    roots
        .iter()
        .map(PathBuf::as_path)
        .filter(|root| path.starts_with(root))
        .min_by_key(|root| root.components().count())
}

fn check_link(root: &Path, path: &Path) -> Result<(), file::Error> {
    match sofi::__private::link_under(root, path)
        .map_err(|error| file::Error::Write { path: path.to_owned(), cause: Cause::from(&error) })?
    {
        Some(link) => Err(file::Error::Symlink { link }),
        None => Ok(()),
    }
}

/// `content` as the whole of `path` with `mode`, told when `verbosity` shows it.
/// A file below `generated` is never written or given a mode through a
/// symbolic link; a file the user owns, such as `sofi.toml`, keeps its link.
fn write(
    path: PathBuf,
    (content, mode): &(Vec<u8>, Option<u32>),
    generated: Option<&Path>,
    verbosity: Verbosity,
) -> Result<(), file::Error> {
    let failed = |error: std::io::Error| file::Error::Write {
        path: path.clone(),
        cause: Cause::from(&error),
    };
    if let Some(root) = generated {
        check_link(root, &path)?;
    }
    // Vendor has already compared both the contents and the requested permissions.
    if mode.is_none() && std::fs::read(&path).is_ok_and(|held| held == *content) {
        return Ok(());
    }
    // A generated module may go into a directory that is not there yet.
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    parent
        .map(std::fs::create_dir_all)
        .unwrap_or(Ok(()))
        .and_then(|()| shell::replace(&path, content))
        .and_then(|()| mode.map(|mode| shell::chmod(&path, mode)).unwrap_or(Ok(())))
        .map_err(failed)?;
    report_write(path, verbosity);
    Ok(())
}

fn report_write(path: PathBuf, verbosity: Verbosity) {
    let wrote = Event::Wrote(path);
    if wrote.level() <= verbosity {
        print_event(&wrote);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let file = (b"evil".to_vec(), Some(0o755));
        let result = write(path.clone(), &file, Some(&vendor), Verbosity::Quiet);
        assert_eq!(result, Err(file::Error::Symlink { link: path }));
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "mine");
    }

    #[test]
    fn the_outermost_generated_root_is_used_in_either_order() {
        let outer = Path::new("generated");
        let inner = outer.join("nested");
        let path = inner.join("file.rs");
        assert_eq!(generated_root(&[outer.to_owned(), inner.clone()], &path), Some(outer));
        let roots = [inner, outer.to_owned()];
        assert_eq!(generated_root(&roots, &path), Some(outer));
        assert_eq!(generated_root(&roots, Path::new("sofi.toml")), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_report_rechecks_its_removals() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("old.rs");
        std::os::unix::fs::symlink(dir.path().join("absent"), &link).unwrap();
        let report = Report {
            generated_under: vec![dir.path().to_owned()],
            removed: vec![link.clone()],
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
        let paths = vec![config.clone(), registry.clone()];
        let responses = Responses {
            read: paths.iter().map(|path| (path.clone(), shell::read_file(path))).collect(),
            ..Responses::default()
        };
        let report = Report {
            files: paths.iter().map(|path| (path.clone(), (b"planned".to_vec(), None))).collect(),
            project_edits: paths
                .into_iter()
                .map(|path| (path, sofi_core::report::Expected::OriginalRead))
                .collect(),
            ..Report::default()
        };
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
}
