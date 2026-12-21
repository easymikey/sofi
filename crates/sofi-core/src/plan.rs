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
//! plan stops at that [`crate::Request`], and every later step is skipped. The shell
//! fetches the answer and plans again from the start; the plan is
//! deterministic, so the same steps run to the same point and one step
//! further. What a plan wants written and printed is the `Report` its last
//! step reports; the plan holds no way to write, and the shell applies it.
//!
//! The answers of the shell are in [`answer`], and only the effect steps of
//! this file build them: a value of one of them is proof that the effect ran.

pub mod answer;
pub mod stage;

use alloc::collections::BTreeSet;
use core::{marker::PhantomData, ops::ControlFlow};
use std::path::{Path, PathBuf};

use sofi_types::{
    package_name::{PackageId, PackageName},
    pin::Pins,
};

use crate::{
    advisory::{self, Advisory, AdvisoryRecord},
    cli::{self, Round},
    command::{Command, generate::work::Generations, vendor::VendorPlans},
    config::{self, Config},
    elements::{LintRequest, ManifestComparisons},
    error,
    event::{Event, Verbosity},
    exchange::{CacheKeys, Query, ReadFile, ReadNpmrc, Request, Requests, Responses},
    fetch::{FetchStatus, Packages, RegistryError},
    file::{self, CopyPairs, Dirs, File, Paths},
    npmrc::{Registries, Registry},
    plan::{
        answer::{
            Audited, Cached, CheckedCopies, ComparedManifests, Fetched, Generated, Linted, Listed,
            Read, Resolved, Vendored,
        },
        stage::{BeforeGenerator, Settled, Stage, Unaudited, Unfetched, Unresolved, Unstarted},
    },
    registry,
    report::{Format, IntoReport, Report, Write},
    resolve::{self, Packuments, PreferredVersions, Resolution},
    stack::Stack,
};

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
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, BTreeSet<PackageName>> {
        ControlFlow::Break(Ok(self.preferred_versions()))
    }
}

/// Why a plan stopped: unanswered requests, a failed step, or a missing config file.
#[derive(Debug)]
enum Stop {
    Requests(Requests),
    Failed(error::Error),
    /// The config file is not there; the registries beside it are, for `or_default`.
    Unconfigured {
        path: PathBuf,
        registries: Registries,
    },
}

/// Pairs independent answers and merges their [`Stop::Requests`] into one shell round.
fn zip_answers<A, B>(first: Result<A, Stop>, second: Result<B, Stop>) -> Result<(A, B), Stop> {
    match (first, second) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(Stop::Requests(left)), Err(Stop::Requests(right))) => {
            Err(Stop::Requests(left.into_iter().chain(right).collect()))
        }
        (Err(Stop::Requests(requests)), Ok(_)) | (Ok(_), Err(Stop::Requests(requests))) => {
            Err(Stop::Requests(requests))
        }
        (Err(Stop::Failed(error)), _) | (_, Err(Stop::Failed(error))) => Err(Stop::Failed(error)),
        (Err(unconfigured @ Stop::Unconfigured { .. }), _)
        | (_, Err(unconfigured @ Stop::Unconfigured { .. })) => Err(unconfigured),
    }
}

impl<E: Into<error::Error>> From<E> for Stop {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

/// Why a search that a command survives found nothing.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum ResolutionFailure {
    /// The search itself failed.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Search(#[from] resolve::Error),
    /// A registry did not hand a packument over.
    #[error(transparent)]
    #[diagnostic(transparent)]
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
    events: Stack<Vec<Event>>,
}

impl<'w> Shell<'w> {
    /// Looks up one typed query, emitting its progress event and stopping if absent.
    fn query<Q: Query>(&mut self, query: Q) -> Result<Q::Answer, Stop> {
        emit(self, query.event());
        Q::answers(self.responses)
            .get(query.key())
            .cloned()
            .ok_or_else(|| Stop::Requests(BTreeSet::from([query.into_request()])))
    }

    /// Emits unique query events in canonical order and returns answers in input order.
    fn query_all<Q: Query + 'w>(
        &mut self,
        queries: impl IntoIterator<Item = Q>,
    ) -> Result<Vec<Q::Answer>, Stop> {
        Ok(self.answered_queries(queries)?.map(|(_, answer)| answer.clone()).collect())
    }

    /// Borrows the answers for replay without cloning packuments or losing request order.
    fn answered_queries<Q: Query + 'w>(
        &mut self,
        queries: impl IntoIterator<Item = Q>,
    ) -> Result<impl Iterator<Item = (Q, &'w Q::Answer)>, Stop> {
        let ordered: Vec<Q> = queries.into_iter().collect();
        let unique: BTreeSet<Q> = ordered.iter().cloned().collect();
        let answers = Q::answers(self.responses);
        emit(self, unique.iter().filter_map(Query::event));
        let requests: Requests = unique
            .into_iter()
            .filter(|query| !answers.contains_key(query.key()))
            .map(Query::into_request)
            .collect();
        requests.is_empty().then_some(()).ok_or(Stop::Requests(requests))?;
        Ok(ordered
            .into_iter()
            .filter_map(move |query| answers.get(query.key()).map(|answer| (query, answer))))
    }

    fn read(&mut self, path: &Path) -> Result<File, Stop> {
        Ok(self.query(ReadFile(path.to_owned()))??)
    }

    /// The registries and tokens of the `.npmrc` in `dir`.
    fn registries(&mut self, dir: &Path) -> Result<Registries, Stop> {
        let text = self.query(ReadNpmrc(dir.to_owned()))??;
        Ok(Registries::read(&text)?)
    }
}

/// Records each batch of visible events without rebuilding the preceding log.
fn emit(shell: &mut Shell<'_>, events: impl IntoIterator<Item = Event>) {
    let visible_events: Vec<_> =
        events.into_iter().filter(|event| event.level() <= shell.verbosity).collect();
    if !visible_events.is_empty() {
        shell.events.push(visible_events);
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
    /// It takes the token only `cli` can make, so no other file of the
    /// crate opens a second project.
    pub(crate) const fn open(
        responses: &'w Responses,
        verbosity: Verbosity,
        _: &cli::Opening,
    ) -> Self {
        let shell = Shell { responses, verbosity, events: Stack::new() };
        Self { shell, format: Format::Text, outcome: Ok(()), stage: PhantomData }
    }

    /// The whole plan of `command`: a value, nothing written yet, or what the
    /// shell has to bring before the plan can go on.
    pub(crate) fn plan<C: Command>(self, command: C) -> Round {
        let (format, write) = (command.format(), command.write());
        let Plan { shell: Shell { mut events, .. }, outcome, .. } =
            command.plan(Self { format, ..self });
        let event_batches: Vec<_> = core::iter::from_fn(|| events.pop()).collect();
        round(outcome, event_batches.into_iter().rev().flatten().collect(), format, write)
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

    /// Effect: compares the value's `(source, destination)` pairs without
    /// buffering file bytes in [`Responses`].
    pub fn check_copies(self) -> Plan<'w, CheckedCopies<T>, stage::CopyChecked<S>>
    where
        S: Settled,
        T: CopyPairs,
    {
        self.step(check_all_copies)
    }

    /// Effect: asks what the cache holds of the cache keys the value names.
    pub fn cached(self) -> Plan<'w, Cached<T>, stage::Cached<S>>
    where
        S: Settled,
        T: CacheKeys,
    {
        self.step(lookup_cache_entries)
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
        self.step(compare_manifest_pairs)
    }

    /// Effect: asks the shell to vendor or bundle packages when configured.
    pub fn vendor(self) -> Plan<'w, Vendored<T>, S>
    where
        S: Settled,
        T: VendorPlans,
    {
        self.step(vendor_all)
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
    /// The shell links the facade, which can depend on this crate but not vice versa.
    pub(crate) fn sofi_version(self) -> Plan<'w, &'static str, S>
    where
        S: Settled,
    {
        let missing = || Stop::Requests([Request::SofiVersion].into());
        self.step(|shell, ()| shell.responses.sofi_version.ok_or_else(missing))
    }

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
        Err(Stop::Requests(requests)) => Round::Requests { requests, events },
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

/// Reads `config_path` and its `Cargo.toml` fallback in the same round.
fn read_config_file(shell: &mut Shell<'_>, config_path: &Path) -> Result<File, Stop> {
    let cargo_path = config_path.with_file_name("Cargo.toml");
    if cargo_path == config_path {
        return shell.read(config_path);
    }
    let (sofi_file, cargo_file) = zip_answers(shell.read(config_path), shell.read(&cargo_path))?;
    Ok(config::select_config_file(sofi_file, cargo_file)?)
}

/// Loads the selected config file and its adjacent `.npmrc` in one round.
fn load_config(shell: &mut Shell<'_>, config_path: &Path) -> Result<Config, Stop> {
    let config_dir = config_path.parent().unwrap_or(Path::new(""));
    let (file, registries) =
        zip_answers(read_config_file(shell, config_path), shell.registries(config_dir))?;
    match file.into_text() {
        Ok((selected_path, text)) => {
            Config::read(&selected_path, &text, registries).map_err(Stop::from)
        }
        Err(file::Error::Missing { path }) => Err(Stop::Unconfigured { path, registries }),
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

/// Collects registry advisories for every resolved package in one round.
fn audit_all<T: Resolvable>(
    shell: &mut Shell<'_>,
    resolved: Resolved<T>,
) -> Result<Audited<Resolved<T>>, Stop> {
    let queries: Vec<(PackageId, Registry)> = Pins::from(&resolved.resolution)
        .into_iter()
        .map(|(name, pin)| {
            let registry = resolved.value.registries().of(&name);
            (PackageId { name, version: pin.version }, registry)
        })
        .collect();
    let results = shell.query_all(queries.iter().cloned())?;
    let advisories = queries
        .into_iter()
        .zip(results)
        .map(|((id, _), records)| advisories_of(&id, records))
        .collect::<Result<Vec<_>, Stop>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok(Audited { value: resolved, advisories })
}

fn advisories_of(
    id: &PackageId,
    records: Result<Vec<AdvisoryRecord>, RegistryError>,
) -> Result<Vec<Advisory>, Stop> {
    let records = records.map_err(|source| advisory::Error::Lookup { id: id.clone(), source })?;
    Ok(records
        .into_iter()
        .map(|record| Advisory { package: id.clone(), id: record.id, title: record.title })
        .collect())
}

/// The files `value` names, batching config, extra files, and `.npmrc` together.
fn read_all<T: Paths>(shell: &mut Shell<'_>, value: T) -> Result<Read<T>, Stop> {
    let config = value.config().map(|path| read_config_file(shell, path)).transpose();
    let files = shell
        .query_all(value.paths().into_iter().map(ReadFile))
        .and_then(|results| results.into_iter().collect::<Result<Vec<_>, _>>().map_err(Stop::from));
    let registries = value.npmrc().map(|dir| shell.registries(&dir)).transpose();
    let ((config, files), registries) = zip_answers(zip_answers(config, files), registries)?;
    Ok(Read { value, config, files, registries: registries.unwrap_or_default() })
}

/// The directories `value` names, listed in one round.
fn list_all<T: Dirs>(shell: &mut Shell<'_>, value: T) -> Result<Listed<T>, Stop> {
    let dirs = value.dirs();
    let listings = shell.query_all(dirs.clone())?;
    let dirs = dirs
        .into_iter()
        .zip(listings)
        .map(|(dir, listing)| {
            let (root, files) = listing?;
            Ok((dir, root, files))
        })
        .collect::<Result<_, Stop>>()?;
    Ok(Listed { value, dirs })
}

/// Compares all `(source, destination)` pairs named by `value` in one round.
fn check_all_copies<T: CopyPairs>(
    shell: &mut Shell<'_>,
    value: T,
) -> Result<CheckedCopies<T>, Stop> {
    let results = shell.query_all(value.pairs())?;
    let statuses = results.into_iter().collect::<Result<Vec<_>, _>>()?;
    Ok(CheckedCopies { value, statuses })
}

/// What the cache holds of the cache keys `value` names, looked up in one round.
fn lookup_cache_entries<T: CacheKeys>(shell: &mut Shell<'_>, value: T) -> Result<Cached<T>, Stop> {
    let found = shell.query_all(value.cache_keys())?;
    Ok(Cached { value, found })
}

/// The packages `value` names, in the cache, requested in one round.
fn fetch_all<T: Packages>(shell: &mut Shell<'_>, value: T) -> Result<Fetched<T>, Stop> {
    let policy = value.tarball_change_policy();
    let packages = value.packages();
    let results = shell.query_all(packages.iter().cloned().map(|package| (package, policy)))?;
    // A failed download ends the plan, but earlier installs remain visible.
    emit(
        shell,
        packages
            .iter()
            .zip(&results)
            .map_while(|(package, result)| Some((package, result.as_ref().ok()?)))
            .filter(|(_, outcome)| outcome.status == FetchStatus::Downloaded)
            .map(|(package, _)| Event::Installed(package.id.clone())),
    );
    let outcomes = packages
        .into_iter()
        .zip(results)
        .map(|(package, result)| result.map(|outcome| (package.id.name, outcome)))
        .collect::<Result<_, _>>()?;
    Ok(Fetched { value, outcomes })
}

/// Compares the manifest pairs supplied by `value` in one round.
fn compare_manifest_pairs<T: ManifestComparisons>(
    shell: &mut Shell<'_>,
    value: T,
) -> Result<ComparedManifests<T>, Stop> {
    let diffs = shell.query_all(value.comparisons())?;
    Ok(ComparedManifests { value, diffs })
}

/// What the generator plans for the jobs `value` names.
fn generate_all<T: Generations>(shell: &mut Shell<'_>, value: T) -> Result<Generated<T>, Stop> {
    let response = shell.query(value.request())?;
    Ok(Generated { value, response })
}

/// Runs an optional vendor/bundle request in the shell without changing the stage.
fn vendor_all<T: VendorPlans>(shell: &mut Shell<'_>, value: T) -> Result<Vendored<T>, Stop> {
    let response = value.vendor_request().map(|req| shell.query(req)).transpose()?;
    Ok(Vendored { value, response })
}

/// The mistakes of the sources of `check`; a manifest that cannot be
/// described fails the plan.
fn check_markup(shell: &mut Shell<'_>, check: &LintRequest) -> Result<Linted, Stop> {
    Ok(Linted { findings: shell.query(check.clone())?? })
}

/// Looks up all missing packuments together after each resolution step.
fn resolve_packages(
    shell: &mut Shell<'_>,
    inputs: &impl Resolvable,
    mut packuments: Packuments,
) -> Result<Result<Resolution, ResolutionFailure>, Stop> {
    loop {
        let step = resolution_step(inputs, &packuments);
        let missing = match step {
            ControlFlow::Break(result) => return Ok(result.map_err(ResolutionFailure::from)),
            ControlFlow::Continue(missing) => missing,
        };
        packuments = match lookup_packuments(shell, inputs.registries(), missing, packuments)? {
            Ok(updated) => updated,
            Err(error) => return Ok(Err(error.into())),
        };
    }
}

fn resolution_step(
    inputs: &impl Resolvable,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, resolve::Error>, BTreeSet<PackageName>> {
    match inputs.preferred_versions_for_tree(packuments) {
        ControlFlow::Break(Err(error)) => ControlFlow::Break(Err(error)),
        ControlFlow::Break(Ok(preferred_versions)) => {
            resolve::resolve_wave(&inputs.requirements(), &preferred_versions, packuments)
        }
        ControlFlow::Continue(missing) => ControlFlow::Continue(missing),
    }
}

/// Shares the parsed packuments across replay rounds.
fn lookup_packuments(
    shell: &mut Shell<'_>,
    registries: &Registries,
    missing_packuments: BTreeSet<PackageName>,
    mut packuments: Packuments,
) -> Result<Result<Packuments, RegistryError>, Stop> {
    let queries = missing_packuments.into_iter().map(|name| {
        let registry = registries.of(&name);
        (name, registry)
    });
    for ((name, registry), answer) in shell.answered_queries(queries)? {
        let response = match answer {
            Ok(response) => response,
            Err(error) => return Ok(Err(with_route_hint(error.clone(), registries))),
        };
        let packument = response.parsed().map_err(|source| registry::Error::Packument {
            name: name.clone(),
            registry: registry.url,
            source: serde::de::Error::custom(source),
        })?;
        packuments = packuments.with_if_absent(name, packument);
    }
    Ok(Ok(packuments))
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
