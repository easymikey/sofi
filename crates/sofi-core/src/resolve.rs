//! Version resolution: from root requests (`name`, npm range) to one exact
//! version per package of the whole dependency tree, as the pins to write.
//! Pure: packuments the search has not been given stop it with
//! `ControlFlow::Continue(missing)`, and the caller adds them and asks again; `Break` carries the result.

use alloc::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
};
use core::{fmt, ops::ControlFlow};
use std::path::PathBuf;

use crate::{
    package_name::{PackageId, PackageName},
    pin::{Pin, Pins},
    range::{ParseError, Range, Version},
    registry::{LegacyShasum, Packument, Release},
};

/// How many versions the search tries before it gives up, so an unsatisfiable range ends.
const MAX_STEPS: u32 = 10_000;

/// An exact version per package, as `[pins]` holds them.
pub type PreferredVersions = BTreeMap<PackageName, Version>;

/// The requirements the resolution starts from.
pub type Requirements = Vec<(PackageName, Requirement)>;

/// Who asked for a range.
///
/// # Examples
///
/// ```
/// # use sofi_core::resolve::Requester;
/// assert_eq!(Requester::Project.to_string(), "the project");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requester {
    /// The project's own dependencies.
    Project,
    /// A package of the tree.
    Package(PackageId),
    /// A library directory of the project, by its path as the config file
    /// writes it.
    Library {
        /// The path.
        path: PathBuf,
    },
}

impl fmt::Display for Requester {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project => write!(f, "the project"),
            Self::Package(id) => write!(f, "{id}"),
            Self::Library { path } => write!(f, "the library at {}", path.display()),
        }
    }
}

/// A range of one package and who asked for it.
///
/// # Examples
///
/// ```
/// # use sofi_core::{range::{ParseError, Range}, resolve::{Requirement, Requester}};
/// # fn main() -> Result<(), ParseError> {
/// let requirement = Requirement { range: "^1".parse::<Range>()?, by: Requester::Project };
/// assert_eq!(requirement.to_string(), "^1 asked by the project");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    /// The range asked.
    pub range: Range,
    /// Who asked.
    pub by: Requester,
}

impl fmt::Display for Requirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} asked by {}", self.range, self.by)
    }
}

/// Why no tree of versions was found.
///
/// # Examples
///
/// ```
/// # use sofi_core::resolve::Error;
/// assert_eq!(
///     Error::Unsettled.to_string(),
///     "no set of versions agrees within the search limit"
/// );
/// ```
#[derive(Debug, PartialEq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// No version satisfies every range asked for the package (one range
    /// when no version satisfies it alone).
    #[error(
        "no version of {name} satisfies {}",
        .requirements.iter().map(ToString::to_string).collect::<Vec<_>>().join(" and ")
    )]
    Conflict {
        /// The package.
        name: PackageName,
        /// The ranges asked of it.
        requirements: Vec<Requirement>,
    },
    /// A matching release only has a legacy shasum.
    #[error(transparent)]
    #[diagnostic(transparent)]
    LegacyShasum(#[from] LegacyShasum),
    /// A dependency of `by`, as written, whose name or range cannot be read.
    #[error("{by} has a dependency {dependency} that cannot be read")]
    Dependency {
        /// Who has the dependency.
        by: Requester,
        /// The dependency's name as written.
        dependency: String,
        /// Which of its name and range is wrong.
        #[source]
        source: ParseError,
    },
    /// The search tried every step it is allowed.
    #[error("no set of versions agrees within the search limit")]
    Unsettled,
}

/// The packuments read so far: the memo the caller keeps between searches.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package_name::PackageName, range::ParseError, registry::Packument, resolve::Packuments};
/// # fn main() -> Result<(), ParseError> {
/// let packuments = Packuments::default()
///     .with("lit".parse::<PackageName>()?, Packument::default());
/// # let _ = packuments;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Packuments(BTreeMap<PackageName, Rc<Packument>>);

impl Packuments {
    /// The memo with the packument of `name` added.
    #[must_use]
    #[expect(clippy::disallowed_methods, reason = "reuse the memo across packument requests")]
    pub fn with(mut self, name: PackageName, packument: Packument) -> Self {
        drop(self.0.insert(name, Rc::new(packument)));
        self
    }

    pub(crate) fn with_missing(mut self, name: PackageName, packument: Rc<Packument>) -> Self {
        self.0.entry(name).or_insert(packument);
        self
    }
}

/// A package of the tree: the version picked and that release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRelease {
    /// The version picked.
    pub version: Version,
    /// That version's release.
    pub release: Rc<Release>,
}

impl ResolvedRelease {
    fn pin(&self) -> Pin {
        Pin { version: self.version.clone(), integrity: self.release.integrity.clone() }
    }
}

/// The resolved tree: the version picked for each package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution(BTreeMap<PackageName, ResolvedRelease>);

impl From<&Resolution> for Pins {
    fn from(resolution: &Resolution) -> Self {
        resolution.0.iter().map(|(name, picked)| (name.clone(), picked.pin())).collect()
    }
}

impl Resolution {
    /// The package `name` of the tree, as picked.
    #[must_use]
    pub fn get(&self, name: &PackageName) -> Option<&ResolvedRelease> {
        self.0.get(name)
    }
}

type SelectedReleases = BTreeMap<PackageName, ResolvedRelease>;

/// The ranges asked of each package so far, in the order they were made.
type RequirementsByPackage = BTreeMap<PackageName, Vec<Requirement>>;

/// A package no version of which satisfies its asks, and how many packages
/// were chosen when that showed.
struct Conflict {
    depth: usize,
    name: PackageName,
    requirements: Vec<Requirement>,
}

impl Conflict {
    fn into_error(self, packuments: &Packuments) -> Error {
        let Self { name, requirements, .. } = self;
        let version =
            packuments.0.get(&name).and_then(|packument| matching_legacy(packument, &requirements));
        match version {
            Some(version) => LegacyShasum(PackageId { name, version }).into(),
            None => Error::Conflict { name, requirements },
        }
    }
}

fn matching_legacy(packument: &Packument, requirements: &[Requirement]) -> Option<Version> {
    if candidates(requirements, packument, None).next().is_some() {
        return None;
    }
    packument
        .shasum_only
        .iter()
        .rev()
        .find(|version| fits_published(version, requirements, packument.latest.as_ref()))
        .cloned()
}

fn fits_published(
    version: &Version,
    requirements: &[Requirement],
    latest: Option<&Version>,
) -> bool {
    requirements.iter().all(|ask| {
        ask.range.allows(version) || (ask.range.as_str() == "*" && Some(version) == latest)
    })
}

enum Outcome {
    Solved(SelectedReleases),
    DeadEnd(Conflict),
}

/// Why a search ends before its outcome: a wavefront of missing packuments, or an error.
enum Stop {
    Request(BTreeSet<PackageName>),
    Failed(Error),
}

/// Registry packuments and the versions the resolver should try first.
struct ResolverInputs<'a> {
    packuments: &'a Packuments,
    preferred_versions: &'a PreferredVersions,
}

/// Ownership-scoped search state mutated in place along the active branch and
/// unwound via [`TrailMark`] on dead-end backtracking.
struct SearchState {
    chosen: SelectedReleases,
    requirements_by_package: RequirementsByPackage,
    remaining_steps: u32,
}

/// Undo token for a single branching decision in [`SearchState`].
struct TrailMark {
    picked: PackageName,
    pushed_asks: Vec<PackageName>,
}

impl SearchState {
    #[expect(
        clippy::disallowed_methods,
        reason = "FBIP trail mutates ownership-scoped branch state in place and unwinds via undo"
    )]
    fn push(
        &mut self,
        name: PackageName,
        picked: ResolvedRelease,
        dependencies: Requirements,
    ) -> TrailMark {
        drop(self.chosen.insert(name.clone(), picked));
        TrailMark {
            picked: name,
            pushed_asks: push_asks(&mut self.requirements_by_package, dependencies),
        }
    }

    fn undo(&mut self, mark: TrailMark) {
        drop(self.chosen.remove(&mark.picked));
        undo_asks(&mut self.requirements_by_package, mark.pushed_asks);
    }
}

fn push_asks(
    requirements_by_package: &mut RequirementsByPackage,
    dependencies: Requirements,
) -> Vec<PackageName> {
    dependencies
        .into_iter()
        .map(|(dep, ask)| push_one_ask(requirements_by_package, dep, ask))
        .collect()
}

#[expect(
    clippy::disallowed_methods,
    reason = "FBIP trail appends one requirement per branch ask and pops it on backtrack"
)]
fn push_one_ask(
    requirements_by_package: &mut RequirementsByPackage,
    dep: PackageName,
    ask: Requirement,
) -> PackageName {
    requirements_by_package.entry(dep.clone()).or_default().push(ask);
    dep
}

fn undo_asks(requirements_by_package: &mut RequirementsByPackage, pushed_asks: Vec<PackageName>) {
    for dep in pushed_asks.into_iter().rev() {
        pop_ask(requirements_by_package, &dep);
    }
}

fn pop_ask(requirements_by_package: &mut RequirementsByPackage, dep: &PackageName) {
    let Some(asks) = requirements_by_package.get_mut(dep) else { return };
    drop(asks.pop());
    if asks.is_empty() {
        drop(requirements_by_package.remove(dep));
    }
}

/// Resolves `requirements` with the available `packuments`, or returns the full
/// wavefront of every currently known package lacking a packument.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package_name::PackageName, range::{ParseError, Range}, resolve::{Requirement, Packuments, Requester, resolve_wave}};
/// # use core::ops::ControlFlow;
/// # use std::collections::BTreeSet;
/// # fn main() -> Result<(), ParseError> {
/// let name = "lit".parse::<PackageName>()?;
/// let ask = Requirement { range: "^3".parse::<Range>()?, by: Requester::Project };
/// let found = resolve_wave(&[(name.clone(), ask)], &Default::default(), &Packuments::default());
/// assert_eq!(found, ControlFlow::Continue(BTreeSet::from([name])));
/// # Ok(())
/// # }
/// ```
pub fn resolve_wave(
    requirements: &[(PackageName, Requirement)],
    preferred_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, BTreeSet<PackageName>> {
    resolve_wave_within(MAX_STEPS, requirements, preferred_versions, packuments)
}

fn resolve_wave_within(
    remaining_steps: u32,
    requirements: &[(PackageName, Requirement)],
    preferred_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, BTreeSet<PackageName>> {
    let inputs = ResolverInputs { packuments, preferred_versions };
    let mut state = SearchState {
        chosen: BTreeMap::new(),
        requirements_by_package: merge_requirements(BTreeMap::new(), requirements.iter().cloned()),
        remaining_steps,
    };
    match search(&inputs, &mut state) {
        Ok(Outcome::Solved(entries)) => ControlFlow::Break(Ok(Resolution(entries))),
        Ok(Outcome::DeadEnd(conflict)) => ControlFlow::Break(Err(conflict.into_error(packuments))),
        Err(Stop::Request(missing)) => ControlFlow::Continue(missing),
        Err(Stop::Failed(error)) => ControlFlow::Break(Err(error)),
    }
}

/// `names` and every package reachable from them through the releases
/// `pinned_versions` names, returning every currently missing packument in one wavefront.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package_name::PackageName, range::ParseError, resolve::{Packuments, tree_of_wave}};
/// # use core::ops::ControlFlow;
/// # fn main() -> Result<(), ParseError> {
/// let names = std::collections::BTreeSet::new();
/// assert_eq!(
///     tree_of_wave(&names, &Default::default(), &Packuments::default()),
///     ControlFlow::Break(Ok(names.clone()))
/// );
/// # Ok(())
/// # }
/// ```
pub fn tree_of_wave(
    names: &BTreeSet<PackageName>,
    pinned_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<BTreeSet<PackageName>, Error>, BTreeSet<PackageName>> {
    let inputs = ResolverInputs { preferred_versions: pinned_versions, packuments };
    let mut seen = names.clone(); // mut: record each dependency when it enters the queue.
    let mut todo: VecDeque<_> = names.iter().collect(); // mut: visit names in discovery order.
    let missing: BTreeSet<PackageName> = core::iter::from_fn(|| {
        Some(queue_dependencies(todo.pop_front()?, &inputs, &mut seen, &mut todo))
    })
    .filter_map(Result::err)
    .collect();
    if missing.is_empty() { ControlFlow::Break(Ok(seen)) } else { ControlFlow::Continue(missing) }
}

/// Queues each new dependency of the pinned release, or asks for its missing packument.
#[expect(
    clippy::disallowed_methods,
    reason = "the FIFO queue and visited set grow without copying earlier entries"
)]
fn queue_dependencies<'a>(
    name: &PackageName,
    inputs: &ResolverInputs<'a>,
    seen: &mut BTreeSet<PackageName>,
    todo: &mut VecDeque<&'a PackageName>,
) -> Result<(), PackageName> {
    let Some(version) = inputs.preferred_versions.get(name) else { return Ok(()) };
    let packument = inputs.packuments.0.get(name).ok_or_else(|| name.clone())?;
    let Some(release) = packument.releases.get(version) else { return Ok(()) };
    let dependencies = release.dependencies.iter().filter_map(|(dependency, range)| {
        (range.is_ok() && seen.insert(dependency.clone())).then_some(dependency)
    });
    todo.extend(dependencies);
    Ok(())
}

/// Chooses a version for the first package asked for and not chosen yet, then
/// for the rest; a dead end comes back as the deepest conflict met.
fn search(inputs: &ResolverInputs<'_>, state: &mut SearchState) -> Result<Outcome, Stop> {
    let missing: BTreeSet<PackageName> = state
        .requirements_by_package
        .keys()
        .filter(|name| !inputs.packuments.0.contains_key(*name))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(Stop::Request(missing));
    }
    let next = state
        .requirements_by_package
        .keys()
        .find(|name| !state.chosen.contains_key(*name))
        .cloned();
    match next {
        None => Ok(Outcome::Solved(core::mem::take(&mut state.chosen))),
        Some(name) => choose_release(inputs, state, &name),
    }
}

/// The resolver inputs and package name when picking a version for `name`.
struct ChoiceContext<'a> {
    inputs: &'a ResolverInputs<'a>,
    name: &'a PackageName,
}

/// Tries the versions of `name` that satisfy its requirements in turn; a dead
/// end comes back as the deepest conflict met.
fn choose_release(
    inputs: &ResolverInputs<'_>,
    state: &mut SearchState,
    name: &PackageName,
) -> Result<Outcome, Stop> {
    let packument = inputs
        .packuments
        .0
        .get(name)
        .ok_or_else(|| Stop::Request(BTreeSet::from([name.clone()])))?;
    let requirements = state.requirements_by_package.get(name).cloned().unwrap_or_default();
    let initial_conflict = Conflict {
        depth: state.chosen.len(),
        name: name.clone(),
        requirements: requirements.clone(),
    };
    let choice = ChoiceContext { inputs, name };
    let attempts = candidates(&requirements, packument, inputs.preferred_versions.get(name))
        .try_fold(initial_conflict, |best, candidate| attempt(&choice, state, best, candidate));
    match attempts {
        ControlFlow::Break(result) => result,
        ControlFlow::Continue(best) => Ok(Outcome::DeadEnd(best)),
    }
}

/// The versions of `packument` that satisfy every ask: `preferred`, then
/// `latest`, then the rest from the highest down. An ask of `*` takes
/// `latest` even when it is a prerelease, which `*` leaves out, as npm does.
fn candidates<'a>(
    requirements: &'a [Requirement],
    packument: &'a Packument,
    preferred: Option<&'a Version>,
) -> impl Iterator<Item = (&'a Version, &'a Rc<Release>)> {
    let fits = move |version: &&Version| requirements.iter().all(|ask| ask.range.allows(version));
    let preferred = preferred.filter(fits);
    let latest = packument.latest.as_ref();
    let tagged = preferred.into_iter().chain(latest.into_iter().filter(move |version| {
        Some(*version) != preferred && fits_published(version, requirements, latest)
    }));
    let rest = packument.releases.iter().rev().filter(move |(version, _)| {
        Some(*version) != preferred && Some(*version) != latest && fits(version)
    });
    tagged.filter_map(|version| packument.releases.get_key_value(version)).chain(rest)
}

/// Chooses `candidate` for `choice.name` and searches on. `Continue` is a dead end
/// (the deeper conflict of it and `best`), `Break` the end of the whole search.
fn attempt(
    choice: &ChoiceContext<'_>,
    state: &mut SearchState,
    best: Conflict,
    candidate: (&Version, &Rc<Release>),
) -> ControlFlow<Result<Outcome, Stop>, Conflict> {
    match state.remaining_steps.checked_sub(1) {
        Some(left) => {
            state.remaining_steps = left;
            descend(choice, state, best, candidate)
        }
        None => ControlFlow::Break(Err(Stop::Failed(Error::Unsettled))),
    }
}

fn descend(
    choice: &ChoiceContext<'_>,
    state: &mut SearchState,
    best: Conflict,
    (version, release): (&Version, &Rc<Release>),
) -> ControlFlow<Result<Outcome, Stop>, Conflict> {
    let picked = ResolvedRelease { version: version.clone(), release: Rc::clone(release) };
    let dependencies = match dependency_requirements(choice.name, &picked) {
        Ok(dependencies) => dependencies,
        Err(error) => return ControlFlow::Break(Err(Stop::Failed(error))),
    };
    let mark = state.push(choice.name.clone(), picked, dependencies);
    match search_with_dependencies(choice.inputs, state, &mark.pushed_asks) {
        Ok(Outcome::DeadEnd(conflict)) => {
            state.undo(mark);
            ControlFlow::Continue(deeper(best, conflict))
        }
        result => ControlFlow::Break(result),
    }
}

/// Checks already-chosen violations and 1-step MAC-1 domain wipeouts for newly
/// constrained dependencies before continuing search.
fn search_with_dependencies(
    inputs: &ResolverInputs<'_>,
    state: &mut SearchState,
    pushed_asks: &[PackageName],
) -> Result<Outcome, Stop> {
    if let Some(conflict) = first_conflict(inputs, state, pushed_asks) {
        return Ok(Outcome::DeadEnd(conflict));
    }
    search(inputs, state)
}

fn first_conflict(
    inputs: &ResolverInputs<'_>,
    state: &SearchState,
    pushed_asks: &[PackageName],
) -> Option<Conflict> {
    let violated = pushed_asks.iter().find_map(|dep| violated_for(inputs, state, dep));
    violated.or_else(|| pushed_asks.iter().find_map(|dep| wipeout_for(inputs, state, dep)))
}

fn violated_for(
    inputs: &ResolverInputs<'_>,
    state: &SearchState,
    dep: &PackageName,
) -> Option<Conflict> {
    let picked = state.chosen.get(dep)?;
    let asks = state.requirements_by_package.get(dep)?;
    let new_ask = core::slice::from_ref(asks.last()?);
    let latest = inputs.packuments.0.get(dep)?.latest.as_ref();
    (!fits_published(&picked.version, new_ask, latest)).then(|| Conflict {
        depth: state.chosen.len(),
        name: dep.clone(),
        requirements: asks.clone(),
    })
}

fn wipeout_for(
    inputs: &ResolverInputs<'_>,
    state: &SearchState,
    dep: &PackageName,
) -> Option<Conflict> {
    if state.chosen.contains_key(dep) {
        return None;
    }
    let packument = inputs.packuments.0.get(dep)?;
    let asks = state.requirements_by_package.get(dep)?;
    candidates(asks, packument, inputs.preferred_versions.get(dep)).next().is_none().then(|| {
        Conflict { depth: state.chosen.len(), name: dep.clone(), requirements: asks.clone() }
    })
}

/// What `picked`, the choice for `name`, asks of its dependencies; a range of
/// the release that cannot be read fails when the release is tried.
fn dependency_requirements(
    name: &PackageName,
    picked: &ResolvedRelease,
) -> Result<Vec<(PackageName, Requirement)>, Error> {
    let by = Requester::Package(PackageId { name: name.clone(), version: picked.version.clone() });
    picked
        .release
        .dependencies
        .iter()
        .map(|(dependency, range)| match range {
            Ok(range) => {
                Ok((dependency.clone(), Requirement { range: range.clone(), by: by.clone() }))
            }
            Err(source) => Err(Error::Dependency {
                by: by.clone(),
                dependency: dependency.to_string(),
                source: source.clone(),
            }),
        })
        .collect()
}

/// `requirements_by_package` with `more` added, each package's asks in the order they were made.
#[expect(clippy::disallowed_methods, reason = "append each ask once in discovery order")]
fn merge_requirements(
    mut requirements_by_package: RequirementsByPackage,
    more: impl IntoIterator<Item = (PackageName, Requirement)>,
) -> RequirementsByPackage {
    for (name, ask) in more {
        requirements_by_package.entry(name).or_default().push(ask);
    }
    requirements_by_package
}

/// The conflict reached after more choices; `first` when they tie.
fn deeper(first: Conflict, second: Conflict) -> Conflict {
    if second.depth > first.depth { second } else { first }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{integrity::Integrity, registry_url::TarballUrl};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use rstest::rstest;

    type TestResult = Result<(), Box<dyn core::error::Error>>;
    type Fallible<T> = Result<T, Box<dyn core::error::Error>>;
    type SearchOutcome = ControlFlow<Result<Resolution, Error>, BTreeSet<PackageName>>;

    /// A packument of `releases` (version, dependencies) whose `latest` tag is
    /// `latest`.
    fn packument(releases: &[(&str, &[(&str, &str)])], latest: &str) -> Fallible<Packument> {
        Ok(Packument {
            releases: releases
                .iter()
                .map(|(version, dependencies)| release(version, dependencies))
                .collect::<Fallible<_>>()?,
            latest: Some(Version::parse(latest)?),
            ..Packument::default()
        })
    }

    /// The release `version` of a test package with `dependencies`.
    fn release(version: &str, dependencies: &[(&str, &str)]) -> Fallible<(Version, Rc<Release>)> {
        Ok((
            Version::parse(version)?,
            Rc::new(Release {
                dependencies: dependencies
                    .iter()
                    .map(|&(package, range)| Ok((name(package)?, range.parse::<Range>())))
                    .collect::<Fallible<_>>()?,
                tarball: TarballUrl::try_from(format!("https://r/{version}.tgz").as_str())?,
                integrity: format!("sha512-{}", STANDARD.encode(format!("{version:\0<64}")))
                    .parse::<Integrity>()?,
            }),
        ))
    }

    /// The releases of a test package: version, dependencies.
    type Releases = &'static [(&'static str, &'static [(&'static str, &'static str)])];

    /// The registry of the tests: name, releases, latest.
    const REGISTRY: &[(&str, Releases, &str)] = &[
        (
            "app",
            &[("1.0.0", &[("lib", "^1.0.0")]), ("1.1.0", &[("lib", "^1.1.0"), ("util", "^2")])],
            "1.1.0",
        ),
        ("lib", &[("1.0.0", &[]), ("1.2.0", &[]), ("2.0.0", &[])], "1.2.0"),
        ("util", &[("1.0.0", &[("lib", "^2")]), ("2.0.0", &[])], "2.0.0"),
        ("a", &[("1.0.0", &[("c", "^1")]), ("2.0.0", &[("c", "^2")])], "2.0.0"),
        ("b", &[("1.0.0", &[("c", "^1")])], "1.0.0"),
        ("c", &[("1.0.0", &[]), ("2.0.0", &[])], "2.0.0"),
        ("next", &[("0.9.0", &[]), ("1.0.0-rc.3", &[])], "1.0.0-rc.3"),
        ("foo", &[("0.9.0", &[]), ("1.0.0-rc.3", &[])], "1.0.0-rc.3"),
        ("zoo", &[("1.0.0", &[("foo", "*")])], "1.0.0"),
        ("bar", &[("1.0.0", &[("foo", "*")])], "1.0.0"),
        ("odd", &[("1.0.0", &[("lib", "banana")])], "1.0.0"),
        ("ws", &[("1.0.0", &[("lib", "^1")]), ("2.0.0", &[("x", "workspace:*")])], "1.0.0"),
    ];

    fn name(text: &str) -> Fallible<PackageName> {
        Ok(text.parse::<PackageName>()?)
    }

    fn packument_of(package: &str) -> Fallible<Packument> {
        let (_, releases, latest) = REGISTRY
            .iter()
            .find(|(package_name, ..)| *package_name == package)
            .ok_or_else(|| format!("{package} is not in the test registry"))?;
        packument(releases, latest)
    }

    /// Adds one package from the test registry to the resolver’s packuments.
    fn with_packument(packuments: Packuments, package: &&str) -> Fallible<Packuments> {
        Ok(packuments.with(name(package)?, packument_of(package)?))
    }

    /// Every packument of the test registry.
    fn registry_packuments() -> Fallible<Packuments> {
        REGISTRY.iter().map(|(package, ..)| package).try_fold(Packuments::default(), with_packument)
    }

    /// The project's ask of `range` for `package`.
    fn root(&(package, range): &(&str, &str)) -> Fallible<(PackageName, Requirement)> {
        Ok((name(package)?, ask(range, Requester::Project)?))
    }

    fn requirements(requests: &[(&str, &str)]) -> Fallible<Requirements> {
        requests.iter().map(root).collect()
    }

    fn preferred_versions(versions: &[(&str, &str)]) -> Fallible<PreferredVersions> {
        versions
            .iter()
            .map(|&(package, version)| Ok((name(package)?, Version::parse(version)?)))
            .collect()
    }

    /// The finished search that picks each `(package, version)` of the registry.
    fn resolved_versions(picks: &[(&str, &str)]) -> Fallible<SearchOutcome> {
        Ok(ControlFlow::Break(Ok(Resolution(picks.iter().map(pick).collect::<Fallible<_>>()?))))
    }

    /// The release `version` of `package` in the registry, picked.
    fn pick(&(package, version): &(&str, &str)) -> Fallible<(PackageName, ResolvedRelease)> {
        let version = Version::parse(version)?;
        let release = packument_of(package)?.releases.get(&version).cloned();
        let release =
            release.ok_or_else(|| format!("{package}@{version} is not in the registry"))?;
        Ok((name(package)?, ResolvedRelease { version, release }))
    }

    fn request(packages: &[&str]) -> Fallible<SearchOutcome> {
        Ok(ControlFlow::Continue(
            packages.iter().map(|package| name(package)).collect::<Fallible<_>>()?,
        ))
    }

    /// `resolve_wave` of the project's `requests` with the `preferred` versions and
    /// every packument in the test registry.
    fn settle(requests: &[(&str, &str)], preferred: &[(&str, &str)]) -> Fallible<SearchOutcome> {
        Ok(resolve_wave(
            &requirements(requests)?,
            &preferred_versions(preferred)?,
            &registry_packuments()?,
        ))
    }

    /// What `resolve_wave` of `requests` answers with no packument, then after
    /// each packument of `names` is added in turn.
    fn responses(requests: &[(&str, &str)], names: &[&str]) -> Fallible<Vec<SearchOutcome>> {
        let requirements = requirements(requests)?;
        let first =
            |count| names.iter().take(count).try_fold(Packuments::default(), with_packument);
        let preferred = PreferredVersions::new();
        (0..=names.len())
            .map(|count| Ok(resolve_wave(&requirements, &preferred, &first(count)?)))
            .collect()
    }

    fn ask(range: &str, by: Requester) -> Fallible<Requirement> {
        Ok(Requirement { range: range.parse::<Range>()?, by })
    }

    fn by(package: &str, version: &str) -> Fallible<Requester> {
        Ok(Requester::Package(PackageId {
            name: name(package)?,
            version: Version::parse(version)?,
        }))
    }

    #[test]
    fn resolution_shares_the_supplied_release() -> TestResult {
        let package = name("lib")?;
        let (version, release) = release("1.0.0", &[])?;
        let registry =
            Packument::new([(version, Rc::clone(&release))].into(), BTreeSet::new(), None);
        let packages = Packuments::default().with(package.clone(), registry);
        let roots = requirements(&[("lib", "^1")])?;
        let tree =
            resolve_wave(&roots, &PreferredVersions::new(), &packages).break_value().unwrap()?;
        assert!(Rc::ptr_eq(&tree.get(&package).unwrap().release, &release));
        Ok(())
    }

    #[test]
    fn legacy_shasum_reports_the_published_version_and_allows_a_sha512_alternative() -> TestResult {
        let registry: Packument = r#"{"versions":{
            "1.1.0":{"dist":{"tarball":"https://r/x.tgz","shasum":"99e6da15afff85964b3a5b02fe0baa19677517a0"}},
            "1.0.0":{"dist":{"tarball":"https://r/y.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}
        },"dist-tags":{"latest":"1.1.0"}}"#.parse()?;
        let packages = Packuments::default().with(name("app")?, registry);
        let search = |requests: &[_]| resolve_wave(requests, &PreferredVersions::new(), &packages);
        let legacy =
            LegacyShasum(PackageId { name: name("app")?, version: Version::parse("1.1.0")? });
        assert_eq!(
            search(&requirements(&[("app", "1.1.0")])?),
            ControlFlow::Break(Err(legacy.into()))
        );
        assert!(matches!(search(&requirements(&[("app", "^1")])?), ControlFlow::Break(Ok(_))));
        assert!(matches!(
            search(&requirements(&[("app", "^2")])?),
            ControlFlow::Break(Err(Error::Conflict { .. }))
        ));
        Ok(())
    }

    #[test]
    fn a_matching_supported_release_keeps_a_dependency_conflict_from_becoming_legacy() -> TestResult
    {
        let registry: Packument = r#"{"versions":{
            "2.0.0":{"dependencies":{"app":"^1"},"dist":{"tarball":"https://r/x.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}},
            "1.1.0":{"dist":{"tarball":"https://r/y.tgz","shasum":"legacy"}},
            "1.0.0":{"dependencies":{"app":"^2"},"dist":{"tarball":"https://r/z.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}}
        }}"#.parse()?;
        let packages = Packuments::default().with(name("app")?, registry);
        assert!(matches!(
            resolve_wave(&requirements(&[("app", "*")])?, &PreferredVersions::new(), &packages),
            ControlFlow::Break(Err(Error::Conflict { .. }))
        ));
        Ok(())
    }

    #[test]
    fn a_search_with_no_packument_needs_the_first_root() -> TestResult {
        assert_eq!(
            resolve_wave(
                &requirements(&[("app", "*")])?,
                &PreferredVersions::new(),
                &Packuments::default()
            ),
            request(&["app"])?
        );
        Ok(())
    }

    #[rstest]
    #[case::root_then_tree(
        &[("app", "^1.0.0")],
        &["app", "lib", "util"],
        &[&["app"][..], &["lib", "util"], &["util"]],
        &[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")],
    )]
    #[case::backtracking(
        &[("a", "*"), ("b", "*")],
        &["a", "b", "c"],
        &[&["a", "b"][..], &["b"], &["c"]],
        &[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")],
    )]
    fn packuments_fed_in_the_order_asked_finish_the_search(
        #[case] requests: &[(&str, &str)],
        #[case] fed: &[&str],
        #[case] missing: &[&[&str]],
        #[case] picks: &[(&str, &str)],
    ) -> TestResult {
        let expected = missing
            .iter()
            .map(|wave| request(wave))
            .chain([resolved_versions(picks)])
            .collect::<Fallible<Vec<_>>>()?;
        assert_eq!(responses(requests, fed)?, expected);
        Ok(())
    }

    #[rstest]
    #[case::tilde(&[("app", "~1.0.0")], &[], &[("app", "1.0.0"), ("lib", "1.2.0")])]
    #[case::caret(&[("app", "^1.0.0")], &[], &[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")])]
    #[case::latest_satisfies(&[("lib", ">=1")], &[], &[("lib", "1.2.0")])]
    #[case::latest_does_not_satisfy(&[("lib", "^2")], &[], &[("lib", "2.0.0")])]
    #[case::highest_remaining(&[("lib", "1.0.0 || 2.0.0")], &[], &[("lib", "2.0.0")])]
    #[case::prerelease_latest(&[("next", "*")], &[], &[("next", "1.0.0-rc.3")])]
    #[case::wildcard_after_foo(&[("foo", "*"), ("zoo", "*")], &[], &[("foo", "1.0.0-rc.3"), ("zoo", "1.0.0")])]
    #[case::wildcard_before_foo(&[("foo", "*"), ("bar", "*")], &[], &[("foo", "1.0.0-rc.3"), ("bar", "1.0.0")])]
    #[case::preferred_prerelease_latest(&[("next", "*")], &[("next", "1.0.0-rc.3")], &[("next", "1.0.0-rc.3")])]
    #[case::prerelease_range(&[("next", "^0.9")], &[], &[("next", "0.9.0")])]
    #[case::asked_twice(&[("lib", "^1"), ("lib", "<1.2.0")], &[], &[("lib", "1.0.0")])]
    #[case::preferred_fits(&[("lib", "^1")], &[("lib", "1.0.0")], &[("lib", "1.0.0")])]
    #[case::preferred_conflicts(&[("a", "*"), ("b", "*")], &[("a", "2.0.0")], &[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")])]
    #[case::older_tried(&[("a", "*"), ("b", "*")], &[], &[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")])]
    #[case::diamond_latest(&[("a", "^2"), ("c", "*")], &[], &[("a", "2.0.0"), ("c", "2.0.0")])]
    #[case::diamond_old(&[("b", "*"), ("c", "*")], &[], &[("b", "1.0.0"), ("c", "1.0.0")])]
    fn the_search_pins_the_best_version_with_its_tree(
        #[case] requests: &[(&str, &str)],
        #[case] preferred: &[(&str, &str)],
        #[case] picks: &[(&str, &str)],
    ) -> TestResult {
        assert_eq!(settle(requests, preferred)?, resolved_versions(picks)?);
        Ok(())
    }

    #[test]
    fn the_search_gives_up_when_its_step_budget_is_spent() -> TestResult {
        assert_eq!(
            resolve_wave_within(
                1,
                &requirements(&[("a", "*"), ("b", "*")])?,
                &PreferredVersions::new(),
                &registry_packuments()?
            ),
            ControlFlow::Break(Err(Error::Unsettled))
        );
        Ok(())
    }

    #[test]
    fn a_preferred_latest_version_spends_one_step_before_backtracking() {
        let roots = requirements(&[("a", "*"), ("b", "*")]).unwrap();
        let preferred = preferred_versions(&[("a", "2.0.0")]).unwrap();
        let registry = registry_packuments().unwrap();

        let result = resolve_wave_within(5, &roots, &preferred, &registry);

        assert_eq!(
            result,
            resolved_versions(&[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")]).unwrap()
        );
    }

    fn app_packument<'a>(
        stable: &[(&'a str, &'a str)],
        latest: &[(&'a str, &'a str)],
        include_stable: bool,
    ) -> Fallible<Packument> {
        let releases: Vec<_> =
            [Some(("2.0.0", latest)), include_stable.then_some(("1.0.0", stable))]
                .into_iter()
                .flatten()
                .collect();
        packument(&releases, "2.0.0")
    }

    fn wide_backtrack_fixture(
        include_stable: bool,
    ) -> Fallible<(Packuments, Requirements, PreferredVersions)> {
        let plugins: Vec<_> = (0..48).map(|i| format!("plugin-{i:02}")).collect();
        let common = plugins.iter().map(|name| (name.as_str(), "*"));
        let latest: Vec<_> = common.clone().chain([("preview", "*"), ("runtime", "^2")]).collect();
        let stable: Vec<_> = common.chain([("runtime", "^1")]).collect();
        let app = app_packument(&stable, &latest, include_stable)?;
        let leaf = packument(&[("1.0.0", &[])], "1.0.0")?;
        let add_leaf =
            |memo: Packuments, package| name(package).map(|n| memo.with(n, leaf.clone()));
        let registry = plugins
            .iter()
            .map(String::as_str)
            .chain(["preview", "runtime"])
            .try_fold(Packuments::default().with(name("app")?, app), add_leaf)?;
        let roots = requirements(&[("app", "*"), ("runtime", "^1")])?;
        let expected = plugins
            .iter()
            .map(String::as_str)
            .chain(["app", "runtime"])
            .map(|package| Ok((name(package)?, Version::parse("1.0.0")?)))
            .collect::<Fallible<PreferredVersions>>()?;
        Ok((registry, roots, expected))
    }

    #[rstest]
    #[case::full_budget(None)]
    #[case::mac1_pruned_budget(Some(51))]
    fn wide_backtrack_keeps_only_the_winning_branch_within_budget(
        #[case] budget: Option<u32>,
    ) -> TestResult {
        let (registry, roots, expected) = wide_backtrack_fixture(true)?;
        let result = match budget {
            Some(steps) => resolve_wave_within(steps, &roots, &PreferredVersions::new(), &registry),
            None => resolve_wave(&roots, &PreferredVersions::new(), &registry),
        };
        let resolution = result.break_value().ok_or("unexpected missing packument")??;
        let picked: PreferredVersions =
            resolution.0.into_iter().map(|(package, pick)| (package, pick.version)).collect();
        assert_eq!(picked, expected);
        Ok(())
    }

    #[test]
    fn wide_backtrack_reports_conflict_in_a_single_step_with_mac1() -> TestResult {
        let (dead_registry, roots, _) = wide_backtrack_fixture(false)?;
        let conflict = resolve_wave_within(1, &roots, &PreferredVersions::new(), &dead_registry);
        assert_eq!(
            conflict,
            ControlFlow::Break(Err(Error::Conflict {
                name: name("runtime")?,
                requirements: vec![ask("^1", Requester::Project)?, ask("^2", by("app", "2.0.0")?)?],
            }))
        );
        Ok(())
    }

    #[test]
    fn the_same_input_gives_the_same_pins() -> TestResult {
        assert_eq!(
            settle(&[("a", "*"), ("b", "*")], &[])?,
            settle(&[("a", "*"), ("b", "*")], &[])?
        );
        Ok(())
    }

    fn to_requester(who: Option<(&str, &str)>) -> Fallible<Requester> {
        who.map(|(pkg, ver)| by(pkg, ver)).unwrap_or(Ok(Requester::Project))
    }

    fn expected_conflict(package: &str, asks: &[(&str, Option<(&str, &str)>)]) -> Fallible<Error> {
        let requirements = asks
            .iter()
            .map(|&(range, who)| ask(range, to_requester(who)?))
            .collect::<Fallible<_>>()?;
        Ok(Error::Conflict { name: name(package)?, requirements })
    }

    #[rstest]
    #[case::disjoint_branches(
        &[("a", "^2"), ("b", "*")],
        expected_conflict("c", &[("^2", Some(("a", "2.0.0"))), ("^1", Some(("b", "1.0.0")))])?,
        "no version of c satisfies ^2 asked by a@2.0.0 and ^1 asked by b@1.0.0",
        None,
    )]
    #[case::project_vs_dependency(
        &[("lib", "^1.1.0"), ("util", "^1")],
        expected_conflict("lib", &[("^1.1.0", None), ("^2", Some(("util", "1.0.0")))])?,
        "no version of lib satisfies ^1.1.0 asked by the project and ^2 asked by util@1.0.0",
        None,
    )]
    #[case::unsatisfied_range(
        &[("lib", "^9")],
        expected_conflict("lib", &[("^9", None)])?,
        "no version of lib satisfies ^9 asked by the project",
        None,
    )]
    #[case::bad_dependency_range(
        &[("odd", "*")],
        Error::Dependency {
            by: by("odd", "1.0.0")?,
            dependency: "lib".to_owned(),
            source: ParseError::Range { text: "banana".to_owned() },
        },
        "odd@1.0.0 has a dependency lib that cannot be read",
        Some("banana is not an npm range"),
    )]
    #[case::workspace_dependency_failure(
        &[("ws", "^2")],
        Error::Dependency {
            by: by("ws", "2.0.0")?,
            dependency: "x".to_owned(),
            source: ParseError::Range { text: "workspace:*".to_owned() },
        },
        "ws@2.0.0 has a dependency x that cannot be read",
        Some("workspace:* is not an npm range"),
    )]
    fn resolution_errors_name_package_requesters_and_causes(
        #[case] reqs: &[(&str, &str)],
        #[case] error: Error,
        #[case] message: &str,
        #[case] cause: Option<&str>,
    ) -> TestResult {
        assert_eq!(error.to_string(), message);
        assert_eq!(core::error::Error::source(&error).map(ToString::to_string).as_deref(), cause);
        assert_eq!(settle(reqs, &[])?, ControlFlow::Break(Err(error)));
        Ok(())
    }

    #[test]
    fn workspace_dependency_fails_only_the_tree_that_reaches_it_and_unknown_asks_packument()
    -> TestResult {
        assert_eq!(
            settle(&[("ws", "^1")], &[])?,
            resolved_versions(&[("ws", "1.0.0"), ("lib", "1.2.0")])?
        );
        assert_eq!(settle(&[("nope", "*")], &[])?, request(&["nope"])?);
        Ok(())
    }

    #[test]
    fn a_library_asks_by_its_path() -> TestResult {
        let by = Requester::Library { path: PathBuf::from("../kit") };
        assert_eq!(ask("^1", by)?.to_string(), "^1 asked by the library at ../kit");
        Ok(())
    }

    #[rstest]
    #[case::follows_pins(
        &["app"],
        &[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0"), ("c", "2.0.0")],
        false,
        &["app", "lib", "util"],
    )]
    #[case::follows_cycle_and_keeps_unpinned(
        &["a"],
        &[("a", "1.0.0")],
        true,
        &["a", "b"],
    )]
    fn tree_of_wave_follows_pins_and_cycles(
        #[case] root_names: &[&str],
        #[case] pins: &[(&str, &str)],
        #[case] cyclic: bool,
        #[case] expected: &[&str],
    ) -> TestResult {
        let roots: BTreeSet<_> = root_names.iter().map(|n| name(n)).collect::<Fallible<_>>()?;
        let pinned = preferred_versions(pins)?;
        let packuments = if cyclic {
            let releases = packument(&[("1.0.0", &[("a", "*"), ("b", "*")])], "1.0.0")?;
            Packuments::default().with(name("a")?, releases)
        } else {
            registry_packuments()?
        };
        let expected: BTreeSet<_> = expected.iter().map(|n| name(n)).collect::<Fallible<_>>()?;
        assert_eq!(tree_of_wave(&roots, &pinned, &packuments), ControlFlow::Break(Ok(expected)));
        Ok(())
    }

    #[rstest]
    #[case::empty_packuments(
        &["app"],
        &[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")],
        &[],
        &["app"],
    )]
    #[case::roots_and_dependencies(
        &["a", "z"],
        &[("a", "1.0.0"), ("c", "1.0.0"), ("z", "1.0.0")],
        &["a"],
        &["c", "z"],
    )]
    #[case::transitive_wave(
        &["app"],
        &[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")],
        &["app"],
        &["lib", "util"],
    )]
    fn tree_of_wave_collects_all_missing_packuments(
        #[case] root_names: &[&str],
        #[case] pins: &[(&str, &str)],
        #[case] present: &[&str],
        #[case] missing: &[&str],
    ) -> TestResult {
        let roots: BTreeSet<_> = root_names.iter().map(|n| name(n)).collect::<Fallible<_>>()?;
        let pinned = preferred_versions(pins)?;
        let packuments = present.iter().try_fold(Packuments::default(), with_packument)?;
        let missing: BTreeSet<_> = missing.iter().map(|n| name(n)).collect::<Fallible<_>>()?;
        assert_eq!(tree_of_wave(&roots, &pinned, &packuments), ControlFlow::Continue(missing));
        Ok(())
    }

    #[test]
    fn resolve_wave_collects_all_missing_roots_and_branch_dependencies_in_one_call() -> TestResult {
        let roots = requirements(&[("a", "*"), ("b", "*")])?;
        assert_eq!(
            resolve_wave(&roots, &PreferredVersions::new(), &Packuments::default()),
            ControlFlow::Continue(BTreeSet::from([name("a")?, name("b")?]))
        );

        let branch_roots = requirements(&[("app", "^1.0.0")])?;
        let app_only = Packuments::default().with(name("app")?, packument_of("app")?);
        assert_eq!(
            resolve_wave(&branch_roots, &PreferredVersions::new(), &app_only),
            ControlFlow::Continue(BTreeSet::from([name("lib")?, name("util")?]))
        );
        Ok(())
    }

    #[test]
    fn fbip_trail_unwind_leaves_zero_residual_requirements_across_backtracks() -> TestResult {
        let leaf = packument(&[("1.0.0", &[])], "1.0.0")?;
        let registry = Packuments::default()
            .with(
                name("a")?,
                packument(
                    &[("2.0.0", &[("b", "*"), ("x", "^2")]), ("1.0.0", &[("k", "^1")])],
                    "2.0.0",
                )?,
            )
            .with(
                name("b")?,
                packument(
                    &[
                        ("2.0.0", &[("ghost-1", "*"), ("x", "^1")]),
                        ("1.0.0", &[("ghost-2", "*"), ("y", "^2")]),
                    ],
                    "2.0.0",
                )?,
            )
            .with(name("c")?, packument(&[("1.0.0", &[("y", "^1")])], "1.0.0")?)
            .with(name("ghost-1")?, leaf.clone())
            .with(name("ghost-2")?, leaf.clone())
            .with(name("k")?, leaf.clone())
            .with(name("x")?, packument(&[("1.0.0", &[]), ("2.0.0", &[])], "2.0.0")?)
            .with(name("y")?, leaf);

        let roots = requirements(&[("a", "*"), ("c", "*")])?;
        let resolution = resolve_wave(&roots, &PreferredVersions::new(), &registry)
            .break_value()
            .ok_or("unexpected missing packument")??;
        let picked: PreferredVersions =
            resolution.0.into_iter().map(|(package, pick)| (package, pick.version)).collect();
        assert_eq!(
            picked,
            preferred_versions(&[("a", "1.0.0"), ("c", "1.0.0"), ("k", "1.0.0"), ("y", "1.0.0")])?
        );

        let initial = merge_requirements(BTreeMap::new(), roots);
        let mut state = SearchState {
            chosen: BTreeMap::new(),
            requirements_by_package: initial.clone(),
            remaining_steps: 100,
        };
        let release_a = pick(&("a", "2.0.0"))?.1;
        let mark_a = state.push(
            name("a")?,
            release_a.clone(),
            dependency_requirements(&name("a")?, &release_a)?,
        );
        let release_b = pick(&("b", "1.0.0"))?.1;
        let mark_b = state.push(
            name("b")?,
            release_b,
            vec![
                (name("a")?, ask("^2", by("b", "1.0.0")?)?),
                (name("ghost-2")?, ask("*", by("b", "1.0.0")?)?),
            ],
        );
        state.undo(mark_b);
        state.undo(mark_a);
        assert!(state.chosen.is_empty());
        assert_eq!(state.requirements_by_package, initial);
        Ok(())
    }
}
