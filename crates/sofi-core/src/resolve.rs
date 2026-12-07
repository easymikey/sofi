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
#[derive(Debug, Clone, Default)]
pub struct Packuments(BTreeMap<PackageName, Rc<Packument>>);

impl Packuments {
    /// The memo with the packument of `name` added.
    #[must_use]
    #[expect(clippy::disallowed_methods, reason = "reuse the memo across packument requests")]
    pub fn with(mut self, name: PackageName, packument: Packument) -> Self {
        drop(self.0.insert(name, Rc::new(packument)));
        self
    }
}

/// A package of the tree: the version picked and that release.
#[derive(Debug, Clone, PartialEq)]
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
#[derive(Debug, PartialEq)]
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

/// Non-empty set of missing packuments, preserving the first encountered name.
struct MissingWave {
    first: PackageName,
    all: BTreeSet<PackageName>,
}

impl MissingWave {
    fn singleton(name: PackageName) -> Self {
        Self { first: name.clone(), all: BTreeSet::from([name]) }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "accumulate unique missing packuments across the wavefront"
    )]
    fn record(&mut self, name: PackageName) {
        let _inserted: bool = self.all.insert(name);
    }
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

/// Resolves `requirements` (package name, range asked and by whom) with the
/// available `packuments`, or names the first packument it lacks.
///
/// One version per package, found by depth-first search: the packages in name
/// order, the versions of each that satisfy every range asked for it so far,
/// the version in `preferred_versions` first, then `latest`, then the highest. A choice
/// that leaves a package with no version is undone and the next version is
/// tried, so a preferred version moves only when nothing fits with it. A
/// conflict names the asks of the package that failed at the deepest point
/// reached.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package_name::PackageName, range::{ParseError, Range}, resolve::{Requirement, Packuments, Requester, resolve}};
/// # use core::ops::ControlFlow;
/// # fn main() -> Result<(), ParseError> {
/// let name = "lit".parse::<PackageName>()?;
/// let ask = Requirement { range: "^3".parse::<Range>()?, by: Requester::Project };
/// let found = resolve(&[(name.clone(), ask)], &Default::default(), &Packuments::default());
/// assert_eq!(found, ControlFlow::Continue(name));
/// # Ok(())
/// # }
/// ```
pub fn resolve(
    requirements: &[(PackageName, Requirement)],
    preferred_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, PackageName> {
    resolve_within(MAX_STEPS, requirements, preferred_versions, packuments)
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

fn resolve_within(
    remaining_steps: u32,
    requirements: &[(PackageName, Requirement)],
    preferred_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, PackageName> {
    match resolve_wave_within(remaining_steps, requirements, preferred_versions, packuments) {
        ControlFlow::Break(result) => ControlFlow::Break(result),
        ControlFlow::Continue(missing) => match missing.into_iter().next() {
            Some(first) => ControlFlow::Continue(first),
            None => ControlFlow::Break(Err(Error::Unsettled)),
        },
    }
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
/// `pinned_versions` names; a package without a pin is in the tree but leads nowhere.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package_name::PackageName, range::ParseError, resolve::{Packuments, tree_of}};
/// # use core::ops::ControlFlow;
/// # fn main() -> Result<(), ParseError> {
/// let names = std::collections::BTreeSet::new();
/// assert_eq!(
///     tree_of(&names, &Default::default(), &Packuments::default()),
///     ControlFlow::Break(Ok(names.clone()))
/// );
/// # Ok(())
/// # }
/// ```
pub fn tree_of(
    names: &BTreeSet<PackageName>,
    pinned_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<BTreeSet<PackageName>, Error>, PackageName> {
    match walk_tree(names, pinned_versions, packuments) {
        ControlFlow::Break(result) => ControlFlow::Break(result),
        ControlFlow::Continue(missing) => ControlFlow::Continue(missing.first),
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
    match walk_tree(names, pinned_versions, packuments) {
        ControlFlow::Break(result) => ControlFlow::Break(result),
        ControlFlow::Continue(missing) => ControlFlow::Continue(missing.all),
    }
}

fn walk_tree(
    names: &BTreeSet<PackageName>,
    pinned_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<BTreeSet<PackageName>, Error>, MissingWave> {
    let inputs = ResolverInputs { preferred_versions: pinned_versions, packuments };
    let mut seen = names.clone(); // mut: record each dependency when it enters the queue.
    let mut todo: VecDeque<_> = names.iter().collect(); // mut: visit names in discovery order.
    let missing = core::iter::from_fn(|| {
        Some(queue_dependencies(todo.pop_front()?, &inputs, &mut seen, &mut todo))
    })
    .filter_map(Result::err)
    .fold(None, |wave: Option<MissingWave>, name| match wave {
        Some(mut wave) => {
            wave.record(name);
            Some(wave)
        }
        None => Some(MissingWave::singleton(name)),
    });
    match missing {
        Some(wave) => ControlFlow::Continue(wave),
        None => ControlFlow::Break(Ok(seen)),
    }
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
    let violated = pushed_asks.iter().find_map(|dep| violated_for(state, dep));
    violated.or_else(|| pushed_asks.iter().find_map(|dep| wipeout_for(inputs, state, dep)))
}

fn violated_for(state: &SearchState, dep: &PackageName) -> Option<Conflict> {
    let picked = state.chosen.get(dep)?;
    let asks = state.requirements_by_package.get(dep)?;
    let latest_ask = asks.last()?;
    (!latest_ask.range.allows(&picked.version)).then(|| Conflict {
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
    fn resolved_versions(
        picks: &[(&str, &str)],
    ) -> Fallible<ControlFlow<Result<Resolution, Error>, PackageName>> {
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

    fn request(package: &str) -> Fallible<ControlFlow<Result<Resolution, Error>, PackageName>> {
        Ok(ControlFlow::Continue(name(package)?))
    }

    /// `resolve` of the project's `requests` with the `preferred` versions and
    /// every packument in the test registry.
    fn settle(
        requests: &[(&str, &str)],
        preferred: &[(&str, &str)],
    ) -> Fallible<ControlFlow<Result<Resolution, Error>, PackageName>> {
        Ok(resolve(
            &requirements(requests)?,
            &preferred_versions(preferred)?,
            &registry_packuments()?,
        ))
    }

    /// What `resolve` of `requests` answers with no packument, then after
    /// each packument of `names` is added in turn.
    fn responses(
        requests: &[(&str, &str)],
        names: &[&str],
    ) -> Fallible<Vec<ControlFlow<Result<Resolution, Error>, PackageName>>> {
        let requirements = requirements(requests)?;
        let first =
            |count| names.iter().take(count).try_fold(Packuments::default(), with_packument);
        (0..=names.len())
            .map(first)
            .map(|packuments| Ok(resolve(&requirements, &PreferredVersions::new(), &packuments?)))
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
    fn legacy_shasum_reports_the_published_version_and_allows_a_sha512_alternative() -> TestResult {
        let registry: Packument = r#"{"versions":{
            "1.1.0":{"dist":{"tarball":"https://r/x.tgz","shasum":"99e6da15afff85964b3a5b02fe0baa19677517a0"}},
            "1.0.0":{"dist":{"tarball":"https://r/y.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}
        },"dist-tags":{"latest":"1.1.0"}}"#.parse()?;
        let packages = Packuments::default().with(name("app")?, registry);
        let search = |requests: &[_]| resolve(requests, &PreferredVersions::new(), &packages);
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
            resolve(&requirements(&[("app", "*")])?, &PreferredVersions::new(), &packages),
            ControlFlow::Break(Err(Error::Conflict { .. }))
        ));
        Ok(())
    }

    #[test]
    fn a_search_with_no_packument_needs_the_first_root() -> TestResult {
        assert_eq!(
            resolve(
                &requirements(&[("app", "*")])?,
                &PreferredVersions::new(),
                &Packuments::default()
            ),
            request("app")?
        );
        Ok(())
    }

    #[rstest]
    #[case::root_then_tree(&[("app", "^1.0.0")], &["app", "lib", "util"], &[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")])]
    #[case::backtracking(&[("a", "*"), ("b", "*")], &["a", "b", "c"], &[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")])]
    fn packuments_fed_in_the_order_asked_finish_the_search(
        #[case] requests: &[(&str, &str)],
        #[case] fed: &[&str],
        #[case] picks: &[(&str, &str)],
    ) -> TestResult {
        let expected = fed
            .iter()
            .map(|package| request(package))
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
    fn a_conflict_that_no_choice_avoids_names_every_ask_of_the_package() -> TestResult {
        let error = Error::Conflict {
            name: name("c")?,
            requirements: vec![ask("^2", by("a", "2.0.0")?)?, ask("^1", by("b", "1.0.0")?)?],
        };
        assert_eq!(
            error.to_string(),
            "no version of c satisfies ^2 asked by a@2.0.0 and ^1 asked by b@1.0.0"
        );
        assert_eq!(settle(&[("a", "^2"), ("b", "*")], &[])?, ControlFlow::Break(Err(error)));
        Ok(())
    }

    #[test]
    fn the_search_gives_up_when_its_step_budget_is_spent() -> TestResult {
        assert_eq!(
            resolve_within(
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

        let result = resolve_within(5, &roots, &preferred, &registry);

        assert_eq!(
            result,
            resolved_versions(&[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")]).unwrap()
        );
    }

    #[test]
    fn wide_backtrack_keeps_only_the_winning_branches_asks_and_picks() -> TestResult {
        let plugins: Vec<_> = (0..48).map(|i| format!("plugin-{i:02}")).collect();
        let common = plugins.iter().map(|name| (name.as_str(), "*"));
        let latest: Vec<_> = common.clone().chain([("preview", "*"), ("runtime", "^2")]).collect();
        let stable: Vec<_> = common.chain([("runtime", "^1")]).collect();
        let app = packument(&[("2.0.0", &latest), ("1.0.0", &stable)], "2.0.0")?;
        let leaf = packument(&[("1.0.0", &[])], "1.0.0")?;
        let app_registry = Packuments::default().with(name("app")?, app);
        let mut packages = plugins.iter().map(String::as_str).chain(["preview", "runtime"]);
        let add_leaf =
            |memo: Packuments, package| name(package).map(|n| memo.with(n, leaf.clone()));
        let registry = packages.try_fold(app_registry, add_leaf)?;
        let roots = requirements(&[("app", "*"), ("runtime", "^1")])?;
        let result = resolve(&roots, &PreferredVersions::new(), &registry);
        let resolution = result.break_value().ok_or("unexpected missing packument")??;
        let expected = plugins
            .iter()
            .map(String::as_str)
            .chain(["app", "runtime"])
            .map(|package| Ok((name(package)?, Version::parse("1.0.0")?)))
            .collect::<Fallible<PreferredVersions>>()?;
        let picked: PreferredVersions =
            resolution.0.into_iter().map(|(name, pick)| (name, pick.version)).collect();
        assert_eq!(picked, expected);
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

    #[test]
    fn a_conflict_names_the_package_and_who_asked_for_each_range() -> TestResult {
        let error = Error::Conflict {
            name: name("lib")?,
            requirements: vec![
                ask("^1.1.0", Requester::Project)?,
                ask("^2", by("util", "1.0.0")?)?,
            ],
        };
        assert_eq!(
            error.to_string(),
            "no version of lib satisfies ^1.1.0 asked by the project and ^2 asked by util@1.0.0"
        );
        assert_eq!(
            settle(&[("lib", "^1.1.0"), ("util", "^1")], &[])?,
            ControlFlow::Break(Err(error))
        );
        Ok(())
    }

    #[test]
    fn a_range_nothing_satisfies_is_a_conflict_and_an_unknown_package_a_need() -> TestResult {
        let error = Error::Conflict {
            name: name("lib")?,
            requirements: vec![ask("^9", Requester::Project)?],
        };
        assert_eq!(settle(&[("lib", "^9")], &[])?, ControlFlow::Break(Err(error)));
        assert_eq!(settle(&[("nope", "*")], &[])?, request("nope")?);
        Ok(())
    }

    #[test]
    fn a_release_with_a_range_it_cannot_read_fails_when_it_is_tried() -> TestResult {
        let error = Error::Dependency {
            by: by("odd", "1.0.0")?,
            dependency: "lib".to_owned(),
            source: ParseError::Range { text: "banana".to_owned() },
        };
        assert_eq!(error.to_string(), "odd@1.0.0 has a dependency lib that cannot be read");
        assert_eq!(
            core::error::Error::source(&error).map(ToString::to_string),
            Some("banana is not an npm range".to_owned())
        );
        assert_eq!(settle(&[("odd", "*")], &[])?, ControlFlow::Break(Err(error)));
        Ok(())
    }

    #[test]
    fn a_workspace_dependency_fails_only_the_tree_that_reaches_it() -> TestResult {
        let error = Error::Dependency {
            by: by("ws", "2.0.0")?,
            dependency: "x".to_owned(),
            source: ParseError::Range { text: "workspace:*".to_owned() },
        };
        assert_eq!(settle(&[("ws", "^2")], &[])?, ControlFlow::Break(Err(error)));
        assert_eq!(
            settle(&[("ws", "^1")], &[])?,
            resolved_versions(&[("ws", "1.0.0"), ("lib", "1.2.0")])?
        );
        Ok(())
    }

    #[test]
    fn a_library_asks_by_its_path() -> TestResult {
        let by = Requester::Library { path: PathBuf::from("../kit") };
        assert_eq!(ask("^1", by)?.to_string(), "^1 asked by the library at ../kit");
        Ok(())
    }

    #[test]
    fn the_tree_of_a_name_follows_its_pins() -> TestResult {
        let names = BTreeSet::from([name("app")?]);
        let pinned = preferred_versions(&[
            ("app", "1.1.0"),
            ("lib", "1.2.0"),
            ("util", "2.0.0"),
            ("c", "2.0.0"),
        ])?;
        assert_eq!(
            tree_of(&names, &pinned, &Packuments::default()),
            ControlFlow::Continue(name("app")?)
        );
        assert_eq!(
            tree_of(&names, &pinned, &registry_packuments()?),
            ControlFlow::Break(Ok(BTreeSet::from([name("app")?, name("lib")?, name("util")?])))
        );
        Ok(())
    }

    #[test]
    fn the_tree_requests_roots_before_their_dependencies() {
        let roots = BTreeSet::from([name("a").unwrap(), name("z").unwrap()]);
        let pinned = preferred_versions(&[("a", "1.0.0"), ("c", "1.0.0"), ("z", "1.0.0")]).unwrap();
        let packuments = Packuments::default().with(name("a").unwrap(), packument_of("a").unwrap());
        assert_eq!(
            tree_of(&roots, &pinned, &packuments),
            ControlFlow::Continue(name("z").unwrap())
        );
    }

    #[test]
    fn the_tree_follows_a_cycle_once_and_keeps_unpinned_dependencies() {
        let roots = BTreeSet::from([name("a").unwrap()]);
        let pinned = preferred_versions(&[("a", "1.0.0")]).unwrap();
        let releases = packument(&[("1.0.0", &[("a", "*"), ("b", "*")])], "1.0.0").unwrap();
        let packuments = Packuments::default().with(name("a").unwrap(), releases);
        assert_eq!(
            tree_of(&roots, &pinned, &packuments),
            ControlFlow::Break(Ok(BTreeSet::from([name("a").unwrap(), name("b").unwrap()])))
        );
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
    fn tree_of_wave_collects_all_missing_roots_and_dependencies_in_one_call() -> TestResult {
        let roots = BTreeSet::from([name("a")?, name("z")?]);
        let pinned = preferred_versions(&[("a", "1.0.0"), ("c", "1.0.0"), ("z", "1.0.0")])?;
        let packuments = Packuments::default().with(name("a")?, packument_of("a")?);
        assert_eq!(
            tree_of_wave(&roots, &pinned, &packuments),
            ControlFlow::Continue(BTreeSet::from([name("c")?, name("z")?]))
        );

        let app_roots = BTreeSet::from([name("app")?]);
        let app_pinned =
            preferred_versions(&[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")])?;
        let app_only = Packuments::default().with(name("app")?, packument_of("app")?);
        assert_eq!(
            tree_of_wave(&app_roots, &app_pinned, &app_only),
            ControlFlow::Continue(BTreeSet::from([name("lib")?, name("util")?]))
        );
        Ok(())
    }

    #[test]
    fn wide_backtrack_prunes_dead_branch_in_one_step_with_mac1() -> TestResult {
        let plugins: Vec<_> = (0..48).map(|i| format!("plugin-{i:02}")).collect();
        let common = plugins.iter().map(|name| (name.as_str(), "*"));
        let latest: Vec<_> = common.clone().chain([("preview", "*"), ("runtime", "^2")]).collect();
        let stable: Vec<_> = common.chain([("runtime", "^1")]).collect();
        let leaf = packument(&[("1.0.0", &[])], "1.0.0")?;
        let add_leaf =
            |memo: Packuments, package| name(package).map(|n| memo.with(n, leaf.clone()));

        // Only 1 step is spent on app@2.0.0 before MAC-1 wipes out runtime, leaving
        // 50 steps for app@1.0.0 + 48 plugins + runtime (51 total instead of 100).
        let both = packument(&[("2.0.0", &latest), ("1.0.0", &stable)], "2.0.0")?;
        let registry = plugins
            .iter()
            .map(String::as_str)
            .chain(["preview", "runtime"])
            .try_fold(Packuments::default().with(name("app")?, both), add_leaf)?;
        let roots = requirements(&[("app", "*"), ("runtime", "^1")])?;
        let resolved = resolve_wave_within(51, &roots, &PreferredVersions::new(), &registry)
            .break_value()
            .ok_or("unexpected missing packument")??;
        let expected: PreferredVersions = plugins
            .iter()
            .map(String::as_str)
            .chain(["app", "runtime"])
            .map(|package| Ok((name(package)?, Version::parse("1.0.0")?)))
            .collect::<Fallible<_>>()?;
        let picked: PreferredVersions =
            resolved.0.into_iter().map(|(package, pick)| (package, pick.version)).collect();
        assert_eq!(picked, expected);

        // When only app@2.0.0 exists, MAC-1 reports the runtime conflict in a single step.
        let dead_only = packument(&[("2.0.0", &latest)], "2.0.0")?;
        let dead_registry = plugins
            .iter()
            .map(String::as_str)
            .chain(["preview", "runtime"])
            .try_fold(Packuments::default().with(name("app")?, dead_only), add_leaf)?;
        let conflict = resolve_within(1, &roots, &PreferredVersions::new(), &dead_registry);
        assert_eq!(
            conflict,
            ControlFlow::Break(Err(Error::Conflict {
                name: name("runtime")?,
                requirements: vec![ask("^1", Requester::Project)?, ask("^2", by("app", "2.0.0")?)?,],
            }))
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
