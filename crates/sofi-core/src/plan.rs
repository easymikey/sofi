//! The reading half of the imperative shell, all of it. A [`Plan`] is a run in flight: the shell,
//! the value reached (or the error that stopped it), and the [`stage`] it is
//! at, a type that only says which effects may come next.
//!
//! - pure steps take a function of the command: [`Plan::ready`], [`Plan::map`],
//!   [`Plan::try_map`], [`Plan::and_then`], and [`Plan::report`], which ends every plan;
//! - effect steps take nothing and exist only at the stages that allow them:
//!   [`Plan::config`], [`Plan::lock`], [`Plan::read`],
//!   [`Plan::list`], [`Plan::routes`], [`Plan::resolve`], [`Plan::fetch`],
//!   [`Plan::audit`], [`Plan::describe`], [`Plan::ask`], [`Plan::then`];
//! - [`Plan::or_default`], straight after `config` only, takes a missing
//!   config file for an empty config; any other step fails on it.
//!
//! | stage | effects allowed | next stage |
//! |---|---|---|
//! | `Start` | `lock` (and pure `ready`) | `Loaded` |
//! | `Start` | `config` | `Configured` |
//! | `Configured` | `or_default`; a pure step | `Loaded` |
//! | `Configured`, `Loaded` | `routes` | `Routed` |
//! | `Configured` to `Routed` | `resolve`, `try_resolve` | `Resolved` |
//! | `Resolved` | `audit` | `Audited` |
//! | `Configured` to `Audited` | `fetch` | `Fetched` |
//! | `Configured` to `Fetched` | `describe` | `Described` |
//! | `Configured` to `Described` | `read`, `list`, `ask`, `cached` | `Read<S>`, `Listed<S>`, `Asked<S>`, `Cached<S>` |
//! | `Read<S>`, `Listed<S>`, `Asked<S>`, `Cached<S>` | none: a pure step first | `S`, or `Loaded` for `Configured` |
//! | `Configured` to `Described` | `then::<C>`; pure `report` | `Reported` |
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
    app::{self, Round},
    ask::{Choice, Menu, Prompt},
    command::Command,
    config::Config,
    elements::{self, Check, Finding, Manifests, Module},
    error,
    event::{Event, Verbosity},
    exchange::{InCache, Release, Releases, Request, Responses, Route},
    fetch::{Package, Packages, RegistryError, Tarball, Unpacked},
    file::{self, Dir, Dirs, File, Paths},
    lock::Locked,
    npmrc::{Beside, Routing},
    package::{PackageName, Version},
    registry::{
        self, Packument,
        advisory::{self, Advisory},
    },
    report::{Format, IntoReport, Report, Write},
    resolve::{self, Packuments, Pins, Resolution},
    secret::Text,
};
use answer::{Audited, Cached, Described, Fetched, Linted, Listed, Read, Resolved, Routed};

use stage::{Settled, Stage, Unaudited, Undescribed, Unfetched, Unresolved, Unrouted, Unstarted};

/// A value that can be followed by `.resolve()`: it holds the config whose
/// entries are the roots, and says which pins the search should keep where
/// they still fit.
///
/// # Examples
///
/// ```
/// # use sofi_core::{config::Config, plan::Resolvable};
/// let config = Config::empty("app".into());
/// assert!(config.config().roots().is_empty());
/// ```
#[diagnostic::on_unimplemented(
    message = "`resolve` needs roots: `{Self}` holds no config to resolve",
    label = "this value has no entries to search from",
    note = "resolve a `Config`, a `(Config, flags)` pair, or a struct of yours with `impl plan::Resolvable`"
)]
pub trait Resolvable {
    /// The config whose entries the search starts from.
    fn config(&self) -> &Config;

    /// The requirements the search starts from: the config's, unless the value adds
    /// some of its own (a library folder's dependencies).
    fn requirements(&self) -> resolve::Roots {
        self.config().roots().to_vec()
    }

    /// The pins the search keeps where they still fit.
    fn kept_pins(&self) -> Pins {
        self.config().pins().clone()
    }

    /// The pins the search keeps, when which ones depends on packuments (the
    /// tree of a name follows the pins through them): the packument it
    /// needs first, or the pins. The search calls it again with each packument
    /// it brings.
    fn kept_within(
        &self,
        _known: &Packuments,
    ) -> ControlFlow<Result<Pins, resolve::Error>, PackageName> {
        ControlFlow::Break(Ok(self.kept_pins()))
    }
}

impl Resolvable for Config {
    fn config(&self) -> &Config {
        self
    }
}

/// A config and what the command carries past the search: no struct needed.
impl<T> Resolvable for (Config, T) {
    fn config(&self) -> &Config {
        &self.0
    }
}

/// The `.npmrc` that routes a config's packages is the one beside it.
#[diagnostic::do_not_recommend]
impl<S: Resolvable> Beside for S {
    fn dir(&self) -> PathBuf {
        self.config().dir().to_path_buf()
    }
}

/// Why a plan went no further: the shell has to bring something, or a step failed.
#[derive(Debug)]
enum Stop {
    Requests(Request),
    Failed(error::Error),
}

impl<E: Into<error::Error>> From<E> for Stop {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

/// Why a search that a command survives found nothing.
#[derive(Debug, thiserror::Error)]
pub enum Unsearched {
    /// The search itself failed.
    #[error(transparent)]
    Search(#[from] resolve::Error),
    /// A registry did not hand a packument over.
    #[error(transparent)]
    Registry(#[from] RegistryError),
}

impl From<Unsearched> for error::Error {
    fn from(error: Unsearched) -> Self {
        match error {
            Unsearched::Search(error) => Self::Resolve(error),
            Unsearched::Registry(error) => Self::Registry(error),
        }
    }
}

/// What the effects of a plan look up, and what they have told so far.
#[derive(Debug)]
struct Shell<'w> {
    responses: &'w Responses,
    verbosity: Verbosity,
    events: Vec<Event>,
    /// Questions put so far: each one is answered once, so it numbers its answer.
    asked: usize,
}

impl Shell<'_> {
    fn emit(&mut self, event: Event) {
        let shown = (event.level() <= self.verbosity).then_some(event);
        self.events = [core::mem::take(&mut self.events), shown.into_iter().collect()].concat();
    }

    /// The answer `memo` holds for `key`, or the stop that asks for it.
    fn fetch<K: Ord + Clone, V: Clone>(
        &self,
        memo: impl FnOnce(&Responses) -> &BTreeMap<K, V>,
        key: K,
        request: impl FnOnce(K) -> Request,
    ) -> Result<V, Stop> {
        memo(self.responses).get(&key).cloned().ok_or_else(|| Stop::Requests(request(key)))
    }

    fn read(&mut self, path: &Path) -> Result<File, Stop> {
        self.emit(Event::Reading(path.to_owned()));
        Ok(self.fetch(|a| &a.read, path.to_owned(), Request::Read)??)
    }

    fn lock(&self, manifest: &Path) -> Result<File, Stop> {
        Ok(self.fetch(|a| &a.lock, manifest.to_owned(), Request::Lock)??)
    }

    fn list(&mut self, dir: &Dir) -> Result<(PathBuf, Vec<PathBuf>), Stop> {
        self.emit(Event::Listing(dir.clone()));
        Ok(self.fetch(|a| &a.list, dir.clone(), Request::List)??)
    }

    fn npmrc(&self, dir: &Path) -> Result<Text, Stop> {
        Ok(self.fetch(|a| &a.npmrc, dir.to_owned(), Request::Npmrc)??)
    }

    fn packument(
        &self,
        package: &PackageName,
        by: &Route,
    ) -> Result<Result<String, RegistryError>, Stop> {
        let key = (package.clone(), by.clone());
        self.fetch(|a| &a.packument, key, |(name, route)| Request::Packument { name, route })
    }

    fn advisories(
        &self,
        package: &PackageName,
        release: &Version,
        by: &Route,
    ) -> Result<Result<String, RegistryError>, Stop> {
        let key = (package.clone(), release.clone(), by.clone());
        let request = |(name, version, route)| Request::Advisories { name, version, route };
        self.fetch(|a| &a.advisories, key, request)
    }

    fn install(&self, wanted: &Package, how: Tarball) -> Result<Unpacked, Stop> {
        let request = |(package, tarball)| Request::Install { package: Box::new(package), tarball };
        Ok(self.fetch(|a| &a.install, (wanted.clone(), how), request)??)
    }

    fn cached(&self, release: &Release) -> Result<InCache, Stop> {
        self.fetch(|a| &a.cached, release.clone(), Request::Cached)
    }

    fn describe(
        &self,
        request: &elements::Request,
    ) -> Result<Result<Module, elements::Error>, Stop> {
        self.fetch(|a| &a.describe, request.clone(), Request::Describe)
    }

    fn lint(&self, check: &Check) -> Result<Result<Vec<Finding>, elements::Error>, Stop> {
        self.fetch(|a| &a.lint, check.clone(), Request::Lint)
    }

    fn choose(&mut self, title: &'static str, labels: Vec<&'static str>) -> Result<Choice, Stop> {
        let number = self.asked;
        self.asked += 1;
        let request = |asked| Request::Choose { title, labels, asked };
        Ok(self.fetch(|a| &a.choose, number, request)??)
    }

    fn line(&mut self, title: &str, default: Option<&str>) -> Result<String, Stop> {
        let number = self.asked;
        self.asked += 1;
        let request = |asked| Request::Line {
            title: title.to_owned(),
            default: default.map(str::to_owned),
            asked,
        };
        Ok(self.fetch(|a| &a.line, number, request)??)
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
/// use sofi_core::{Plan, Project, config::Config, plan::{answer::Resolved, stage}};
/// fn in_order(project: Project<'_>, config: Config) -> Plan<'_, Resolved<Config>, stage::Resolved> {
///     project.ready(config).routes().resolve()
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
    held: Result<T, Stop>,
    stage: PhantomData<S>,
}

impl<'w> Plan<'w, (), stage::Start> {
    /// A project nothing is known of but what the shell has brought so far.
    /// It takes the token only `app.rs` can make, so no other file of the
    /// crate opens a second project.
    pub(crate) const fn open(
        responses: &'w Responses,
        verbosity: Verbosity,
        _: &app::Opening,
    ) -> Self {
        let shell = Shell { responses, verbosity, events: Vec::new(), asked: 0 };
        Self { shell, format: Format::Text, held: Ok(()), stage: PhantomData }
    }

    /// The whole plan of `command`: a value, nothing written yet, or what the
    /// shell has to bring before the plan can go on.
    pub(crate) fn plan<C: Command>(self, command: C) -> Round {
        let (format, write) = (command.format(), command.write());
        let Plan { shell: Shell { events, .. }, held, .. } = command.plan(Self { format, ..self });
        round(held, events, format, write)
    }
}

impl<'w, R: Resolvable, S: Stage> Plan<'w, Routed<R>, S> {
    /// Effect: asks the registries for packuments until the search is over.
    /// A search that fails is the plan's failure.
    pub fn resolve(self) -> Plan<'w, Resolved<R>, stage::Resolved>
    where
        S: Unresolved,
    {
        self.step(resolved)
    }

    /// Effect: the same search, for a command that survives its failure:
    /// the value comes back with the error. That includes a registry that
    /// does not answer: its answer is a value like any other.
    pub fn try_resolve(self) -> Plan<'w, Result<Resolved<R>, (R, Unsearched)>, stage::Resolved>
    where
        S: Unresolved,
    {
        self.step(try_resolved)
    }
}

impl<'w, T, S: Stage> Plan<'w, Resolved<T>, S> {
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
        let Self { mut shell, format, held, .. } = self;
        let held = held.and_then(|held| act(&mut shell, held));
        Plan { shell, format, held, stage: PhantomData }
    }

    /// Pure: a plan that holds `value` and has read nothing, as `std::future::ready`.
    pub fn ready<U>(self, value: U) -> Plan<'w, U, stage::Loaded>
    where
        S: Unstarted,
    {
        self.step(|_, _| Ok(value))
    }

    /// Effect: the config file at `path`, or that it is missing. The next
    /// step fails on a missing file, unless it is [`Plan::or_default`].
    pub fn config(self, path: &Path) -> Plan<'w, Config, stage::Configured>
    where
        S: Unstarted,
    {
        self.step(|shell, _| configured(shell, path))
    }

    /// Effect: the packages of the nearest `package-lock.json` above `manifest`.
    pub fn lock(self, manifest: &Path) -> Plan<'w, Locked, stage::Loaded>
    where
        S: Unstarted,
    {
        self.step(|shell, _| locked(shell, manifest))
    }

    /// Pure: goes on from the value by a plan of its own, as `Option::and_then`:
    /// `f` gets the value and a plan at this stage, and every way it can take
    /// ends at the same stage `N`. A failed plan skips `f`.
    pub fn and_then<U, N>(
        self,
        f: impl FnOnce(T, Plan<'w, (), S>) -> Plan<'w, U, N>,
    ) -> Plan<'w, U, N> {
        let Self { shell, format, held, stage } = self;
        match held {
            Ok(value) => f(value, Plan { shell, format, held: Ok(()), stage }),
            Err(stop) => Plan { shell, format, held: Err(stop), stage: PhantomData },
        }
    }

    /// Pure: a step that cannot fail.
    pub fn map<U>(self, pure: impl FnOnce(T) -> U) -> Plan<'w, U, S::Settled> {
        self.step(|_, held| Ok(pure(held)))
    }

    /// Pure: a step that can fail, with the error of its module.
    pub fn try_map<U, E: error::Fault>(
        self,
        pure: impl FnOnce(T) -> Result<U, E>,
    ) -> Plan<'w, U, S::Settled> {
        self.step(|_, held| Ok(pure(held)?))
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

    /// Effect: asks what the cache holds of the releases the value names.
    pub fn cached(self) -> Plan<'w, Cached<T>, stage::Cached<S>>
    where
        S: Settled,
        T: Releases,
    {
        self.step(|shell, value| cached_all(shell, value))
    }

    /// Effect: asks the value's question, unless a flag answered it. An
    /// answer that will not do is asked again.
    pub fn ask<A: Clone>(
        self,
        prompt: impl FnOnce(&T) -> Prompt<A>,
    ) -> Plan<'w, (T, A), stage::Asked<S>>
    where
        S: Settled,
    {
        self.step(|shell, value| answered(shell, prompt(&value)).map(|answer| (value, answer)))
    }

    /// Effect: reads the `.npmrc` beside the value: registries and tokens.
    pub fn routes(self) -> Plan<'w, Routed<T>, stage::Routed>
    where
        S: Unrouted,
        T: Beside,
    {
        self.step(routed)
    }

    /// Effect: downloads and unpacks the packages the value names.
    pub fn fetch(self) -> Plan<'w, Fetched<T>, stage::Fetched>
    where
        S: Unfetched,
        T: Packages,
    {
        self.step(fetch_all)
    }

    /// Effect: describes the manifests the value names.
    pub fn describe(self) -> Plan<'w, Described<T>, stage::Described>
    where
        S: Undescribed,
        T: Manifests,
    {
        self.step(describe_all)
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
        self.step(|_, held| Ok(held.report(format)))
    }
}

impl<'w, S: Stage> Plan<'w, (), S> {
    /// The same run, from the start of a command of its own.
    fn restart(self) -> Project<'w> {
        let Self { shell, format, held, .. } = self;
        Plan { shell, format, held, stage: PhantomData }
    }
}

impl<'w, S: Stage> Plan<'w, Check, S> {
    /// Effect: checks the markup against the manifest's elements. It goes
    /// where `describe` goes: once, and last.
    pub fn lint(self) -> Plan<'w, Linted, stage::Described>
    where
        S: Undescribed,
    {
        self.step(|shell, check| linted(shell, &check))
    }
}

impl<'w> Plan<'w, Config, stage::Configured> {
    /// Pure: a missing config file is an empty config, as `Entry::or_default`
    /// makes a missing entry. A file that is there and broken stays an error.
    pub fn or_default(self) -> Plan<'w, Config, stage::Loaded> {
        let Self { shell, format, held, .. } = self;
        Plan { shell, format, held: held.or_else(empty_when_missing), stage: PhantomData }
    }
}

/// How a plan ended, for the shell: what to bring, or what to do and say.
fn round(held: Result<Report, Stop>, events: Vec<Event>, format: Format, write: Write) -> Round {
    match held {
        Err(Stop::Requests(request)) => Round::Requests { request, events },
        Ok(outcome) => Round::Done { result: Ok(written(outcome, write, format)), format, events },
        Err(Stop::Failed(error)) => Round::Done { result: Err(Box::new(error)), format, events },
    }
}

/// `report` as it is, or as the lines that say what would have been written.
fn written(report: Report, write: Write, format: Format) -> Report {
    match write {
        Write::Apply => report,
        Write::Preview => report.preview(format),
    }
}

/// The empty config of the directory of a config file that is missing; any
/// other stop stays.
fn empty_when_missing(stop: Stop) -> Result<Config, Stop> {
    match stop {
        Stop::Failed(error::Error::File(file::Error::Missing { path })) => {
            Ok(Config::empty(path.parent().map_or_else(PathBuf::new, Path::to_path_buf)))
        }
        Stop::Requests(_) | Stop::Failed(_) => Err(stop),
    }
}

/// The config file at `path`.
fn configured(shell: &mut Shell<'_>, path: &Path) -> Result<Config, Stop> {
    let (path, text) = shell.read(path)?.found()?;
    Config::read(&path, &text).map_err(|problems| error::Error::Config { problems }.into())
}

/// The packages of the lock above `manifest`.
fn locked(shell: &mut Shell<'_>, manifest: &Path) -> Result<Locked, Stop> {
    shell.emit(Event::Reading(manifest.to_owned()));
    Ok(Locked::lock(manifest, shell.lock(manifest)?)?)
}

/// The `.npmrc` beside `value`.
fn routed<T: Beside>(shell: &mut Shell<'_>, value: T) -> Result<Routed<T>, Stop> {
    shell.emit(Event::Routing(value.dir()));
    let routing = Routing::read(&shell.npmrc(&value.dir())?)?;
    Ok(Routed { value, routing })
}

/// The search of `value`; a search that fails fails the plan.
fn resolved<R: Resolvable>(
    shell: &mut Shell<'_>,
    Routed { value, routing }: Routed<R>,
) -> Result<Resolved<R>, Stop> {
    let resolution = searched(shell, &value, &routing, Packuments::default())??;
    Ok(Resolved { value, routing, resolution })
}

/// The search of `value`; a search that fails comes back with the value.
fn try_resolved<R: Resolvable>(
    shell: &mut Shell<'_>,
    Routed { value, routing }: Routed<R>,
) -> Result<Result<Resolved<R>, (R, Unsearched)>, Stop> {
    Ok(match searched(shell, &value, &routing, Packuments::default())? {
        Ok(resolution) => Ok(Resolved { value, routing, resolution }),
        Err(error) => Err((value, error)),
    })
}

/// What the registries warn of each package of the search.
fn audit_all<T>(shell: &mut Shell<'_>, value: Resolved<T>) -> Result<Audited<Resolved<T>>, Stop> {
    let advisories = value
        .resolution
        .pins()
        .into_iter()
        .map(|(name, pin)| audited(shell, &value.routing, name, pin.version))
        .collect::<Result<Vec<_>, Stop>>()?
        .concat();
    Ok(Audited { value, advisories })
}

/// The files `value` names.
fn read_all<T: Paths>(shell: &mut Shell<'_>, value: T) -> Result<Read<T>, Stop> {
    let files = value.paths().iter().map(|path| shell.read(path)).collect::<Result<_, _>>()?;
    Ok(Read { value, files })
}

/// The directories `value` names.
fn list_all<T: Dirs>(shell: &mut Shell<'_>, value: T) -> Result<Listed<T>, Stop> {
    let dirs = value
        .dirs()
        .into_iter()
        .map(|dir| shell.list(&dir).map(|(root, files)| (dir, root, files)))
        .collect::<Result<_, _>>()?;
    Ok(Listed { value, dirs })
}

/// What the cache holds of the releases `value` names.
fn cached_all<T: Releases>(shell: &Shell<'_>, value: T) -> Result<Cached<T>, Stop> {
    let found =
        value.releases().iter().map(|release| shell.cached(release)).collect::<Result<_, _>>()?;
    Ok(Cached { value, found })
}

/// The packages `value` names, in the cache.
fn fetch_all<T: Packages>(shell: &mut Shell<'_>, value: T) -> Result<Fetched<T>, Stop> {
    let unpacked = value
        .packages()
        .iter()
        .map(|package| installed(shell, package, value.tarball()))
        .collect::<Result<_, _>>()?;
    Ok(Fetched { value, unpacked })
}

/// The manifests `value` names, described.
fn describe_all<T: Manifests>(shell: &mut Shell<'_>, value: T) -> Result<Described<T>, Stop> {
    let modules = value
        .requests()
        .iter()
        .map(|request| described(shell, request))
        .collect::<Result<_, _>>()?;
    Ok(Described { value, modules })
}

/// The mistakes of the sources of `check`; a manifest that cannot be
/// described fails the plan.
fn linted(shell: &mut Shell<'_>, check: &Check) -> Result<Linted, Stop> {
    shell.emit(Event::Describing(elements::Manifest::File(check.manifest.clone())));
    Ok(Linted { findings: shell.lint(check)?? })
}

/// `package` in the cache, and what became of it.
fn installed(
    shell: &mut Shell<'_>,
    package: &Package,
    tarball: Tarball,
) -> Result<(PackageName, Unpacked), Stop> {
    shell.emit(Event::Installing { name: package.name.clone(), version: package.version.clone() });
    Ok((package.name.clone(), shell.install(package, tarball)?))
}

/// The module of the manifest `request` names, or why it has none.
fn described(
    shell: &mut Shell<'_>,
    request: &elements::Request,
) -> Result<Result<Module, elements::Error>, Stop> {
    shell.emit(Event::Describing(request.manifest.clone()));
    shell.describe(request)
}

/// The advisories of `name` at `version`, asked of the registry that serves it.
fn audited(
    shell: &mut Shell<'_>,
    routing: &Routing,
    name: PackageName,
    version: Version,
) -> Result<Vec<Advisory>, Stop> {
    let route = routing.of(&name);
    shell.emit(Event::Auditing {
        name: name.clone(),
        version: version.clone(),
        registry: route.registry.clone(),
    });
    Ok(match shell.advisories(&name, &version, &route)? {
        Ok(text) => Advisory::parse(&name, &version, &text),
        Err(source) => Err(advisory::Error::Lookup { name, version, source }),
    }?)
}

/// The search of `value`, fed packuments until it is done. The outer error
/// is what the shell has yet to bring; the inner one is the search failing or
/// a registry that does not answer.
fn searched(
    shell: &mut Shell<'_>,
    value: &impl Resolvable,
    routing: &Routing,
    packuments: Packuments,
) -> Result<Result<Resolution, Unsearched>, Stop> {
    let step = match value.kept_within(&packuments) {
        ControlFlow::Break(Err(error)) => ControlFlow::Break(Err(error)),
        ControlFlow::Break(Ok(kept)) => resolve::resolve(&value.requirements(), &kept, &packuments),
        ControlFlow::Continue(name) => ControlFlow::Continue(name),
    };
    match step {
        ControlFlow::Break(found) => Ok(found.map_err(Unsearched::from)),
        ControlFlow::Continue(name) => match looked_up(shell, routing, &name)? {
            Ok(packument) => searched(shell, value, routing, packuments.with(name, packument)),
            Err(error) => Ok(Err(error.into())),
        },
    }
}

/// The packument of `name`, asked of the registry that serves it, or why the
/// registry did not hand it over.
fn looked_up(
    shell: &mut Shell<'_>,
    routing: &Routing,
    name: &PackageName,
) -> Result<Result<Packument, RegistryError>, Stop> {
    let route = routing.of(name);
    shell.emit(Event::LookingUp { name: name.clone(), registry: route.registry.clone() });
    match shell.packument(name, &route)? {
        Ok(text) => text.parse().map(Ok).map_err(|source| {
            registry::Error::Packument { name: name.clone(), registry: route.registry, source }
                .into()
        }),
        Err(error) => Ok(Err(hinted(error, routing))),
    }
}

/// `error`, with the hint at a private scope when it is the miss of a scoped
/// package whose scope no line routes.
fn hinted(error: RegistryError, routing: &Routing) -> RegistryError {
    match error {
        RegistryError::NotFound { name, registry } => {
            match name.scope().filter(|_| !routing.is_routed(&name)) {
                Some(_) => RegistryError::NotFoundUnrouted { name, registry },
                None => RegistryError::NotFound { name, registry },
            }
        }
        other @ (RegistryError::NotFoundUnrouted { .. }
        | RegistryError::Mismatch
        | RegistryError::NoAnswer { .. }
        | RegistryError::Unauthorized { .. }) => other,
    }
}

/// The answer to `prompt`.
fn answered<A: Clone>(shell: &mut Shell<'_>, prompt: Prompt<A>) -> Result<A, Stop> {
    match prompt {
        Prompt::Given(answer) => Ok(answer),
        Prompt::Choose(menu) => picked(shell, &menu),
        Prompt::Text { title, default, parse } => typed(shell, (&title, default.as_deref()), parse),
    }
}

/// A choice of `menu`: asked again for as long as the answer is none of it.
fn picked<A: Clone>(shell: &mut Shell<'_>, menu: &Menu<A>) -> Result<A, Stop> {
    let choices = menu.labels().len();
    let refused = match shell.choose(menu.title, menu.labels())? {
        Choice::At(position) => menu.pick(position).ok_or_else(|| Event::Rejected {
            answer: position.saturating_add(1).to_string(),
            reason: format!("the choices are 1 to {choices}"),
        }),
        Choice::Other(answer) => {
            Err(Event::Rejected { answer, reason: format!("type a number from 1 to {choices}") })
        }
    };
    refused.or_else(|rejected| {
        shell.emit(rejected);
        picked(shell, menu)
    })
}

/// A typed line that parses: asked again for as long as it does not.
fn typed<A>(
    shell: &mut Shell<'_>,
    (title, default): (&str, Option<&str>),
    parse: fn(&str) -> Result<A, String>,
) -> Result<A, Stop> {
    let answer = shell.line(title, default)?;
    parse(&answer).or_else(|reason| {
        shell.emit(Event::Rejected { answer, reason });
        typed(shell, (title, default), parse)
    })
}

#[cfg(test)]
mod run_cases;
