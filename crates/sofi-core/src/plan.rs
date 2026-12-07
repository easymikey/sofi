//! The reading half of the imperative shell, all of it. A [`Plan`] is a run in flight: the shell,
//! the value reached (or the error that stopped it), and the [`stage`] it is
//! at, a type that only says which effects may come next.
//!
//! - pure steps take a function of the command: [`Plan::ready`], [`Plan::map`],
//!   [`Plan::try_map`], [`Plan::and_then`], and [`Plan::report`], which ends every plan;
//! - effect steps take nothing and exist only at the stages that allow them:
//!   [`Plan::config`], [`Plan::read`],
//!   [`Plan::list`], [`Plan::resolve`], [`Plan::fetch`],
//!   [`Plan::audit`], [`Plan::compare_manifests`], [`Plan::generate`], [`Plan::lint`], [`Plan::then`];
//! - [`Plan::or_default`], straight after `config` only, takes a missing
//!   config file for an empty config; any other step fails on it.
//!
//! The `.npmrc` beside a config file is read with it: the registries and
//! tokens it names are part of the [`Config`], or of what a read brings
//! ([`Paths::npmrc`]).
//!
//! | stage | effects allowed | next stage |
//! |---|---|---|
//! | `Start` | pure `ready` | `Loaded` |
//! | `Start` | `config` | `Configured` |
//! | `Configured` | `or_default`; a pure step | `Loaded` |
//! | `Configured`, `Loaded` | `resolve`, `try_resolve` | `Resolved` |
//! | `Resolved` | `audit` | `Audited` |
//! | `Configured` to `Audited` | `fetch` | `Fetched` |
//! | `Configured` to `Fetched` | `compare_manifests`, `generate`, `lint` | `GeneratorAnswered` |
//! | `Configured` to `GeneratorAnswered` | `read`, `list`, `cached` | `Read<S>`, `Listed<S>`, `Cached<S>` |
//! | `Read<S>`, `Listed<S>`, `Cached<S>` | none: a pure step first | `S`, or `Loaded` for `Configured` |
//! | `Configured` to `GeneratorAnswered` | `then::<C>`; pure `report` | `Reported` |
//! | `Reported` | none | |
//!
//! The ways of a [`Plan::and_then`] all end at the same stage.
//!
//! A plan reaches nothing: an effect step looks up what the shell has
//! brought so far ([`Responses`]), and when the answer is not there yet the
//! plan stops at that [`Request`], and every later step is skipped. The shell
//! fetches the answer and plans again from the start; the plan is
//! deterministic, so the same steps run to the same point and one step
//! further. What a plan wants written and printed is the `Report` its last
//! step reports; the plan holds no way to write, and the shell applies it.
//!
//! The answers of the shell are in [`answer`], and only the effect steps of
//! this file build them: a value of one of them is proof that the effect ran.

pub mod answer;
pub mod stage;

use alloc::collections::BTreeMap;
use core::{marker::PhantomData, ops::ControlFlow};
use std::path::{Path, PathBuf};

use crate::{
    advisory::{self, Advisory, AdvisoryRecord},
    cli::{self, Round},
    command::{Command, generate::work::Generations},
    config::{self, Config},
    elements::{self, FileFinding, LintRequest, ManifestComparisons, ManifestDiff},
    error,
    event::{Event, Verbosity},
    exchange::{CacheKeys, CodegenRequest, CodegenResponse, InCache, Registry, Request, Responses},
    fetch::{FetchOutcome, FetchStatus, Package, Packages, RegistryError, TarballChangePolicy},
    file::{self, Dir, Dirs, File, Paths},
    integrity::Integrity,
    npmrc::Registries,
    package_name::{PackageId, PackageName},
    pin::Pins,
    registry::{self, Packument},
    report::{Format, IntoReport, Report, Write},
    resolve::{self, Packuments, PreferredVersions, Resolution},
    secret::Text,
};
use answer::{
    Audited, Cached, ComparedManifests, Fetched, Generated, Linted, Listed, Read, Resolved,
};

use stage::{BeforeGenerator, Settled, Stage, Unaudited, Unfetched, Unresolved, Unstarted};

/// A value that can be followed by `.resolve()`: it says which requirements
/// the search starts from and which preferences it keeps where they still
/// fit, and which registries serve the packages.
///
/// # Examples
///
/// ```
/// # use sofi_core::{npmrc::Registries, plan::Resolvable, resolve::{PreferredVersions, Requirements}};
/// struct Nothing(Registries);
///
/// impl Resolvable for Nothing {
///     fn requirements(&self) -> Requirements {
///         Vec::new()
///     }
///
///     fn preferred_versions(&self) -> PreferredVersions {
///         PreferredVersions::new()
///     }
///
///     fn registries(&self) -> &Registries {
///         &self.0
///     }
/// }
///
/// assert!(Nothing(Registries::default()).requirements().is_empty());
/// ```
#[diagnostic::on_unimplemented(
    message = "`resolve` needs requirements: `{Self}` holds no config to resolve",
    label = "this value has no entries to search from",
    note = "resolve a struct of yours with `impl plan::Resolvable`: the config and the path libraries it reads"
)]
pub trait Resolvable {
    /// The requirements the search starts from: the config's, plus any the
    /// value adds of its own (a library folder's dependencies).
    fn requirements(&self) -> resolve::Requirements;

    /// The preferences the search keeps where they still fit.
    fn preferred_versions(&self) -> PreferredVersions;

    /// The registries and tokens that serve the packages: the `.npmrc` beside the config.
    fn registries(&self) -> &Registries;

    /// The preferences the search keeps, when which ones depends on packuments (the
    /// tree of a name follows the preferences through them): the packument it
    /// needs first, or the preferences. The search calls it again with each packument
    /// it brings.
    fn preferred_versions_for_tree(
        &self,
        _packuments: &Packuments,
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, PackageName> {
        ControlFlow::Break(Ok(self.preferred_versions()))
    }
}

/// Why a plan went no further: the shell has to bring something, or a step failed.
#[derive(Debug)]
enum Stop {
    Requests(Request),
    Failed(error::Error),
    /// The config file is not there; the registries beside it are, for `or_default`.
    Unconfigured {
        path: PathBuf,
        registries: Registries,
    },
}

impl<E: Into<error::Error>> From<E> for Stop {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

/// Why a search that a command survives found nothing.
#[derive(Debug, thiserror::Error)]
pub enum ResolutionFailure {
    /// The search itself failed.
    #[error(transparent)]
    Search(#[from] resolve::Error),
    /// A registry did not hand a packument over.
    #[error(transparent)]
    Registry(#[from] RegistryError),
}

impl From<ResolutionFailure> for error::Error {
    fn from(error: ResolutionFailure) -> Self {
        match error {
            ResolutionFailure::Search(error) => Self::Resolve(error),
            ResolutionFailure::Registry(error) => Self::Registry(error),
        }
    }
}

/// What the effects of a plan look up, and what they have told so far.
#[derive(Debug)]
struct Shell<'w> {
    responses: &'w Responses,
    verbosity: Verbosity,
    events: Vec<Event>,
}

impl Shell<'_> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the plan's events grow in place; rebuilding the list per event is quadratic"
    )]
    fn emit(&mut self, event: Event) {
        let shown = (event.level() <= self.verbosity).then_some(event);
        self.events.extend(shown);
    }

    /// The answer `memo` holds for `key`, or the stop that asks for it.
    fn lookup<K: Ord + Clone, V: Clone>(
        &self,
        memo: impl FnOnce(&Responses) -> &BTreeMap<K, V>,
        key: K,
        request: impl FnOnce(K) -> Request,
    ) -> Result<V, Stop> {
        memo(self.responses).get(&key).cloned().ok_or_else(|| Stop::Requests(request(key)))
    }

    fn read(&mut self, path: &Path) -> Result<File, Stop> {
        self.emit(Event::Reading(path.to_owned()));
        Ok(self.lookup(|a| &a.read, path.to_owned(), Request::Read)??)
    }

    /// The files at `paths`; those the shell has not read yet are asked in one request.
    fn read_each(&mut self, paths: &[PathBuf]) -> Result<Vec<File>, Stop> {
        paths.iter().cloned().map(Event::Reading).for_each(|event| self.emit(event));
        let unread: Vec<PathBuf> =
            paths.iter().filter(|path| !self.responses.read.contains_key(*path)).cloned().collect();
        match unread.as_slice() {
            [] => paths.iter().map(|path| self.file_response(path)).collect(),
            [..] => Err(Stop::Requests(Request::Reads(unread))),
        }
    }

    /// The file at `path`, as the shell brought it.
    fn file_response(&self, path: &Path) -> Result<File, Stop> {
        Ok(self.lookup(|a| &a.read, path.to_owned(), Request::Read)??)
    }

    fn list(&mut self, dir: &Dir) -> Result<(PathBuf, Vec<PathBuf>), Stop> {
        self.emit(Event::Listing(dir.clone()));
        Ok(self.lookup(|a| &a.list, dir.clone(), Request::List)??)
    }

    fn npmrc(&self, dir: &Path) -> Result<Text, Stop> {
        Ok(self.lookup(|a| &a.npmrc, dir.to_owned(), Request::Npmrc)??)
    }

    /// The registries and tokens of the `.npmrc` in `dir`.
    fn registries(&mut self, dir: &Path) -> Result<Registries, Stop> {
        self.emit(Event::Npmrc(dir.to_path_buf()));
        Ok(Registries::read(&self.npmrc(dir)?)?)
    }

    fn packument(
        &self,
        package: &PackageName,
        by: &Registry,
    ) -> Result<Result<String, RegistryError>, Stop> {
        let key = (package.clone(), by.clone());
        self.lookup(|a| &a.packument, key, |(name, registry)| Request::Packument { name, registry })
    }

    fn advisories(
        &self,
        release: &PackageId,
        by: &Registry,
    ) -> Result<Result<Vec<AdvisoryRecord>, RegistryError>, Stop> {
        let key = (release.clone(), by.clone());
        let request = |(id, registry)| Request::Advisories { id, registry };
        self.lookup(|a| &a.advisories, key, request)
    }

    fn fetch(
        &self,
        requested_package: &Package,
        policy: TarballChangePolicy,
    ) -> Result<FetchOutcome, Stop> {
        let request = |(package, tarball_change_policy)| Request::Fetch {
            package: Box::new(package),
            tarball_change_policy,
        };
        Ok(self.lookup(|a| &a.fetch, (requested_package.clone(), policy), request)??)
    }

    fn cached(&self, key: &Integrity) -> Result<InCache, Stop> {
        self.lookup(|a| &a.cached, key.clone(), Request::Cached)
    }

    fn manifest_diff(
        &self,
        comparison: &elements::ManifestComparison,
    ) -> Result<Result<ManifestDiff, elements::Error>, Stop> {
        self.lookup(|a| &a.manifest_diffs, comparison.clone(), Request::CompareManifests)
    }

    fn lint(&self, check: &LintRequest) -> Result<Result<Vec<FileFinding>, elements::Error>, Stop> {
        self.lookup(|a| &a.lint, check.clone(), Request::Lint)
    }

    fn generate(
        &self,
        request: &CodegenRequest,
    ) -> Result<Result<CodegenResponse, Vec<String>>, Stop> {
        self.lookup(
            |a| &a.generate,
            request.clone(),
            |request| Request::Generate(Box::new(request)),
        )
    }
}

/// Where every plan starts: a project nothing is known about yet.
pub type Project<'w> = Plan<'w, (), stage::Start>;

/// A run in flight, at stage `S`, holding `T`. Every step takes the plan by
/// value; after a failure the steps that follow are skipped.
///
/// An effect out of order, or twice, is a type error with a sentence:
///
/// ```
/// use sofi_core::{Plan, Project, plan::{Resolvable, answer::Resolved, stage}};
/// fn in_order<R: Resolvable>(project: Project<'_>, value: R) -> Plan<'_, Resolved<R>, stage::Resolved> {
///     project.ready(value).resolve()
/// }
/// ```
///
/// What the types refuse (an effect twice, out of order, or an answer made by
/// hand) is pinned by the `compile_fail` doctests of `tests/compile_fail.md`.
#[derive(Debug)]
#[must_use = "a plan is a run in flight: go on from it, or return it from `Command::plan`"]
pub struct Plan<'w, T, S = stage::Reported> {
    shell: Shell<'w>,
    format: Format,
    outcome: Result<T, Stop>,
    stage: PhantomData<S>,
}

impl<'w> Plan<'w, (), stage::Start> {
    /// A project nothing is known of but what the shell has brought so far.
    /// It takes the token only `app.rs` can make, so no other file of the
    /// crate opens a second project.
    pub(crate) const fn open(
        responses: &'w Responses,
        verbosity: Verbosity,
        _: &cli::Opening,
    ) -> Self {
        let shell = Shell { responses, verbosity, events: Vec::new() };
        Self { shell, format: Format::Text, outcome: Ok(()), stage: PhantomData }
    }

    /// The whole plan of `command`: a value, nothing written yet, or what the
    /// shell has to bring before the plan can go on.
    pub(crate) fn plan<C: Command>(self, command: C) -> Round {
        let (format, write) = (command.format(), command.write());
        let Plan { shell: Shell { events, .. }, outcome, .. } =
            command.plan(Self { format, ..self });
        round(outcome, events, format, write)
    }
}

impl<'w, R: Resolvable, S: Stage> Plan<'w, R, S> {
    /// Effect: asks the registries for packuments until the search is over.
    /// A search that fails is the plan's failure.
    pub fn resolve(self) -> Plan<'w, Resolved<R>, stage::Resolved>
    where
        S: Unresolved,
    {
        self.step(resolve_required)
    }

    /// Effect: the same search, for a command that survives its failure:
    /// the value comes back with the error. That includes a registry that
    /// does not answer: its answer is a value like any other.
    pub fn try_resolve(
        self,
    ) -> Plan<'w, Result<Resolved<R>, (R, ResolutionFailure)>, stage::Resolved>
    where
        S: Unresolved,
    {
        self.step(try_resolve_packages)
    }
}

impl<'w, T: Resolvable, S: Stage> Plan<'w, Resolved<T>, S> {
    /// Effect: asks the registry of each resolved package what it warns of
    /// the version picked.
    pub fn audit(self) -> Plan<'w, Audited<Resolved<T>>, stage::Audited>
    where
        S: Unaudited,
    {
        self.step(audit_all)
    }
}

impl<'w, T, S: Stage> Plan<'w, T, S> {
    /// The only place the answers meet a plan: `act` on what it holds, and
    /// the plan at stage `N`.
    fn step<U, N>(self, act: impl FnOnce(&mut Shell<'w>, T) -> Result<U, Stop>) -> Plan<'w, U, N> {
        let Self { mut shell, format, outcome, .. } = self;
        let outcome = outcome.and_then(|value| act(&mut shell, value));
        Plan { shell, format, outcome, stage: PhantomData }
    }

    /// Pure: a plan that holds `value` and has read nothing, as `std::future::ready`.
    pub fn ready<U>(self, value: U) -> Plan<'w, U, stage::Loaded>
    where
        S: Unstarted,
    {
        self.step(|_, _| Ok(value))
    }

    /// Effect: the config file at `path`, or that it is missing, and the
    /// `.npmrc` beside it. The next step fails on a missing file, unless it
    /// is [`Plan::or_default`].
    pub fn config(self, path: &Path) -> Plan<'w, Config, stage::Configured>
    where
        S: Unstarted,
    {
        self.step(|shell, _| load_config(shell, path))
    }

    /// Pure: goes on from the value by a plan of its own, as `Option::and_then`:
    /// `f` gets the value and a plan at this stage, and every way it can take
    /// ends at the same stage `N`. A failed plan skips `f`.
    pub fn and_then<U, N>(
        self,
        f: impl FnOnce(T, Plan<'w, (), S>) -> Plan<'w, U, N>,
    ) -> Plan<'w, U, N> {
        let Self { shell, format, outcome, stage } = self;
        match outcome {
            Ok(value) => f(value, Plan { shell, format, outcome: Ok(()), stage }),
            Err(stop) => Plan { shell, format, outcome: Err(stop), stage: PhantomData },
        }
    }

    /// Exposes a completed failure to a command that can recover from it.
    pub(crate) fn attempt(self) -> Plan<'w, Result<T, error::Error>, S> {
        let Self { shell, format, outcome, stage } = self;
        let outcome = match outcome {
            Ok(value) => Ok(Ok(value)),
            Err(Stop::Failed(error)) => Ok(Err(error)),
            Err(stop) => Err(stop),
        };
        Plan { shell, format, outcome, stage }
    }

    /// Pure: a step that cannot fail.
    pub fn map<U>(self, pure: impl FnOnce(T) -> U) -> Plan<'w, U, S::Settled> {
        self.step(|_, value| Ok(pure(value)))
    }

    /// Pure: a step that can fail, with the error of its module.
    pub fn try_map<U, E: error::Fault>(
        self,
        pure: impl FnOnce(T) -> Result<U, E>,
    ) -> Plan<'w, U, S::Settled> {
        self.step(|_, value| Ok(pure(value)?))
    }

    /// Effect: reads the files the plan's value wants.
    pub fn read(self) -> Plan<'w, Read<T>, stage::Read<S>>
    where
        S: Settled,
        T: Paths,
    {
        self.step(read_all)
    }

    /// Effect: lists the files of the value's directories.
    pub fn list(self) -> Plan<'w, Listed<T>, stage::Listed<S>>
    where
        S: Settled,
        T: Dirs,
    {
        self.step(list_all)
    }

    /// Effect: asks what the cache holds of the cache keys the value names.
    pub fn cached(self) -> Plan<'w, Cached<T>, stage::Cached<S>>
    where
        S: Settled,
        T: CacheKeys,
    {
        self.step(|shell, value| lookup_cache_entries(shell, value))
    }

    /// Effect: downloads and unpacks the packages the value names.
    pub fn fetch(self) -> Plan<'w, Fetched<T>, stage::Fetched>
    where
        S: Unfetched,
        T: Packages,
    {
        self.step(fetch_all)
    }

    /// Compares each manifest pair supplied by the value.
    pub fn compare_manifests(self) -> Plan<'w, ComparedManifests<T>, stage::GeneratorAnswered>
    where
        S: BeforeGenerator,
        T: ManifestComparisons,
    {
        self.step(compare_all)
    }

    /// Effect: asks the generator what the jobs the value names would write.
    /// This uses the plan's generator step.
    pub fn generate(self) -> Plan<'w, Generated<T>, stage::GeneratorAnswered>
    where
        S: BeforeGenerator,
        T: Generations,
    {
        self.step(generate_all)
    }

    /// The plan of the command `C` the value is: one command inside
    /// another. The command is always named (`.then::<Add>()`), so the file
    /// says who runs whom and a command that reaches itself shows.
    pub fn then<C: Command>(self) -> Plan<'w, Report>
    where
        S: Settled,
        T: Into<C>,
    {
        self.and_then(|command, rest| command.into().plan(rest.restart()))
    }

    /// Pure, and the last step of every plan: what the value wants written
    /// and said, as data for the shell to apply. The value is told the format
    /// of the command being run (`Command::format`); no stage carries it.
    pub fn report(self) -> Plan<'w, Report>
    where
        S: Settled,
        T: IntoReport,
    {
        let format = self.format;
        self.step(|_, value| Ok(value.report(format)))
    }
}

impl<'w, S: Stage> Plan<'w, (), S> {
    /// The same run, from the start of a command of its own.
    fn restart(self) -> Project<'w> {
        let Self { shell, format, outcome, .. } = self;
        Plan { shell, format, outcome, stage: PhantomData }
    }
}

impl<'w, S: Stage> Plan<'w, LintRequest, S> {
    /// Checks the markup against the manifest's elements as the plan's generator step.
    pub fn lint(self) -> Plan<'w, Linted, stage::GeneratorAnswered>
    where
        S: BeforeGenerator,
    {
        self.step(|shell, check| check_markup(shell, &check))
    }
}

impl<'w> Plan<'w, Config, stage::Configured> {
    /// Pure: a missing config file is an empty config, as `Entry::or_default`
    /// makes a missing entry. A file that is there and broken stays an error.
    pub fn or_default(self) -> Plan<'w, Config, stage::Loaded> {
        let Self { shell, format, outcome, .. } = self;
        Plan { shell, format, outcome: outcome.or_else(empty_when_missing), stage: PhantomData }
    }
}

/// How a plan ended, for the shell: what to bring, or what to do and say.
fn round(outcome: Result<Report, Stop>, events: Vec<Event>, format: Format, write: Write) -> Round {
    match outcome {
        Err(Stop::Requests(request)) => Round::Requests { request, events },
        Ok(report) => {
            Round::Done { result: Ok(apply_write_mode(report, write, format)), format, events }
        }
        Err(Stop::Failed(error)) => Round::Done { result: Err(Box::new(error)), format, events },
        Err(Stop::Unconfigured { path, .. }) => {
            let error = error::Error::from(file::Error::Missing { path });
            Round::Done { result: Err(Box::new(error)), format, events }
        }
    }
}

/// `report` as it is, or as the lines that say what would have been written.
fn apply_write_mode(report: Report, write: Write, format: Format) -> Report {
    match write {
        Write::Apply => report,
        Write::Preview => report.preview(format),
    }
}

/// The empty config of the directory of a config file that is missing; any
/// other stop stays.
fn empty_when_missing(stop: Stop) -> Result<Config, Stop> {
    match stop {
        Stop::Unconfigured { path, registries } => {
            Ok(Config::empty(path.parent().map(Path::to_path_buf).unwrap_or_default(), registries))
        }
        Stop::Requests(_) | Stop::Failed(_) => Err(stop),
    }
}

/// The file that holds the config looked for at `config`: it, or the
/// `Cargo.toml` beside it.
fn read_config(shell: &mut Shell<'_>, config: &Path) -> Result<File, Stop> {
    let sofi_toml = shell.read(config)?;
    let cargo_toml = config.with_file_name("Cargo.toml");
    if cargo_toml == config {
        return Ok(sofi_toml);
    }
    Ok(config::select_config_file(sofi_toml, shell.read(&cargo_toml)?)?)
}

/// The config file at `path`, and the `.npmrc` beside it.
fn load_config(shell: &mut Shell<'_>, path: &Path) -> Result<Config, Stop> {
    let file = read_config(shell, path)?;
    let registries = shell.registries(path.parent().unwrap_or(Path::new("")))?;
    match file.into_text() {
        Ok((found, text)) => Config::read(&found, &text, registries)
            .map_err(|problems| error::Error::Config { problems }.into()),
        Err(file::Error::Missing { path: missing }) => {
            Err(Stop::Unconfigured { path: missing, registries })
        }
        Err(error) => Err(error.into()),
    }
}

/// The search of `value`; a search that fails fails the plan.
fn resolve_required<R: Resolvable>(shell: &mut Shell<'_>, value: R) -> Result<Resolved<R>, Stop> {
    let resolution = resolve_packages(shell, &value, Packuments::default())??;
    Ok(Resolved { value, resolution })
}

/// The search of `value`; a search that fails comes back with the value.
fn try_resolve_packages<R: Resolvable>(
    shell: &mut Shell<'_>,
    value: R,
) -> Result<Result<Resolved<R>, (R, ResolutionFailure)>, Stop> {
    Ok(match resolve_packages(shell, &value, Packuments::default())? {
        Ok(resolution) => Ok(Resolved { value, resolution }),
        Err(error) => Err((value, error)),
    })
}

/// What the registries warn of each package of the search.
fn audit_all<T: Resolvable>(
    shell: &mut Shell<'_>,
    value: Resolved<T>,
) -> Result<Audited<Resolved<T>>, Stop> {
    let advisories = Pins::from(&value.resolution)
        .into_iter()
        .map(|(name, pin)| {
            audit_release(
                shell,
                value.value.registries(),
                &PackageId { name, version: pin.version },
            )
        })
        .collect::<Result<Vec<_>, Stop>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok(Audited { value, advisories })
}

/// The files `value` names.
fn read_all<T: Paths>(shell: &mut Shell<'_>, value: T) -> Result<Read<T>, Stop> {
    let config = value.config().map(|config| read_config(shell, config)).transpose()?;
    let paths = value.paths();
    let others = shell.read_each(paths.get(usize::from(config.is_some())..).unwrap_or_default())?;
    let files = config.into_iter().chain(others).collect();
    let registries =
        value.npmrc().map(|dir| shell.registries(&dir)).transpose()?.unwrap_or_default();
    Ok(Read { value, files, registries })
}

/// The directories `value` names.
fn list_all<T: Dirs>(shell: &mut Shell<'_>, value: T) -> Result<Listed<T>, Stop> {
    let dirs = value
        .dirs()
        .into_iter()
        .map(|dir| {
            let (root, files) = shell.list(&dir)?;
            Ok((dir, root, files))
        })
        .collect::<Result<_, Stop>>()?;
    Ok(Listed { value, dirs })
}

/// What the cache holds of the cache keys `value` names.
fn lookup_cache_entries<T: CacheKeys>(shell: &Shell<'_>, value: T) -> Result<Cached<T>, Stop> {
    let found = value.cache_keys().iter().map(|key| shell.cached(key)).collect::<Result<_, _>>()?;
    Ok(Cached { value, found })
}

/// The packages `value` names, in the cache.
fn fetch_all<T: Packages>(shell: &mut Shell<'_>, value: T) -> Result<Fetched<T>, Stop> {
    let outcomes = value
        .packages()
        .iter()
        .map(|package| fetch_package(shell, package, value.tarball_change_policy()))
        .collect::<Result<_, _>>()?;
    Ok(Fetched { value, outcomes })
}

/// Compares the manifest pairs supplied by `value` in order.
fn compare_all<T: ManifestComparisons>(
    shell: &mut Shell<'_>,
    value: T,
) -> Result<ComparedManifests<T>, Stop> {
    let diffs = value
        .comparisons()
        .iter()
        .map(|comparison| compare_manifests(shell, comparison))
        .collect::<Result<_, _>>()?;
    Ok(ComparedManifests { value, diffs })
}

/// What the generator plans for the jobs `value` names.
fn generate_all<T: Generations>(shell: &mut Shell<'_>, value: T) -> Result<Generated<T>, Stop> {
    let response = shell.generate(&value.request())?;
    Ok(Generated { value, response })
}

/// The mistakes of the sources of `check`; a manifest that cannot be
/// described fails the plan.
fn check_markup(shell: &mut Shell<'_>, check: &LintRequest) -> Result<Linted, Stop> {
    shell.emit(Event::Describing(elements::Manifest::File(check.manifest.clone())));
    Ok(Linted { findings: shell.lint(check)?? })
}

/// `package` in the cache, and what became of it.
fn fetch_package(
    shell: &mut Shell<'_>,
    package: &Package,
    tarball_change_policy: TarballChangePolicy,
) -> Result<(PackageName, FetchOutcome), Stop> {
    let outcome = shell.fetch(package, tarball_change_policy)?;
    (outcome.status == FetchStatus::Downloaded)
        .then(|| package.id.clone())
        .into_iter()
        .map(Event::Installed)
        .for_each(|event| shell.emit(event));
    Ok((package.id.name.clone(), outcome))
}

/// The diff or error for one requested comparison.
fn compare_manifests(
    shell: &mut Shell<'_>,
    comparison: &elements::ManifestComparison,
) -> Result<Result<ManifestDiff, elements::Error>, Stop> {
    shell.emit(Event::Describing(comparison.after.clone()));
    shell.manifest_diff(comparison)
}

/// The advisories of the release `id`, asked of the registry that serves it.
fn audit_release(
    shell: &mut Shell<'_>,
    registries: &Registries,
    id: &PackageId,
) -> Result<Vec<Advisory>, Stop> {
    let registry = registries.of(&id.name);
    shell.emit(Event::Auditing { id: id.clone(), registry: registry.url.clone() });
    let records = shell
        .advisories(id, &registry)?
        .map_err(|source| advisory::Error::Lookup { id: id.clone(), source })?;
    Ok(records
        .into_iter()
        .map(|record| Advisory { package: id.clone(), id: record.id, title: record.title })
        .collect())
}

/// The search of `value`, fed packuments until it is done. The outer error
/// is what the shell has yet to bring; the inner one is the search failing or
/// a registry that does not answer.
fn resolve_packages(
    shell: &mut Shell<'_>,
    value: &impl Resolvable,
    packuments: Packuments,
) -> Result<Result<Resolution, ResolutionFailure>, Stop> {
    let step = match value.preferred_versions_for_tree(&packuments) {
        ControlFlow::Break(Err(error)) => ControlFlow::Break(Err(error)),
        ControlFlow::Break(Ok(preferred_versions)) => {
            resolve::resolve(&value.requirements(), &preferred_versions, &packuments)
        }
        ControlFlow::Continue(name) => ControlFlow::Continue(name),
    };
    match step {
        ControlFlow::Break(found) => Ok(found.map_err(ResolutionFailure::from)),
        ControlFlow::Continue(name) => match lookup_packument(shell, value.registries(), &name)? {
            Ok(packument) => resolve_packages(shell, value, packuments.with(name, packument)),
            Err(error) => Ok(Err(error.into())),
        },
    }
}

/// The packument of `name`, asked of the registry that serves it, or why the
/// registry did not hand it over.
fn lookup_packument(
    shell: &mut Shell<'_>,
    registries: &Registries,
    name: &PackageName,
) -> Result<Result<Packument, RegistryError>, Stop> {
    let registry = registries.of(name);
    shell.emit(Event::LookingUp { name: name.clone(), registry: registry.url.clone() });
    match shell.packument(name, &registry)? {
        Ok(text) => text.parse().map(Ok).map_err(|source| {
            registry::Error::Packument { name: name.clone(), registry: registry.url, source }.into()
        }),
        Err(error) => Ok(Err(with_route_hint(error, registries))),
    }
}

/// `error`, with the hint at a private scope when it is the miss of a scoped
/// package whose scope no line routes.
fn with_route_hint(error: RegistryError, registries: &Registries) -> RegistryError {
    match error {
        RegistryError::NotFound { name, registry } => {
            match name.scope().filter(|_| !registries.is_routed(&name)) {
                Some(_) => RegistryError::NotFoundUnrouted { name, registry },
                None => RegistryError::NotFound { name, registry },
            }
        }
        other @ (RegistryError::NotFoundUnrouted { .. }
        | RegistryError::Mismatch
        | RegistryError::NotPackument { .. }
        | RegistryError::LegacyShasum(_)
        | RegistryError::NoVersion { .. }
        | RegistryError::Archive { .. }
        | RegistryError::NoAnswer { .. }
        | RegistryError::Certificate { .. }
        | RegistryError::Unauthorized { .. }) => other,
    }
}

#[cfg(test)]
mod run_cases;
