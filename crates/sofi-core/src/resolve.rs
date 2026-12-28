//! Dependency resolution with one pinned version per package.
//!
//! `ControlFlow::Continue(missing)` requests more registry metadata. Retry with the updated
//! metadata until `Break` returns the result.

use alloc::{
    collections::{BTreeMap, BTreeSet, btree_map, btree_map::Entry},
    sync::Arc,
};
use core::{fmt, ops::ControlFlow};
use std::path::PathBuf;

use sofi_types::{
    package_name::{PackageId, PackageName},
    pin::{Pin, Pins},
    range::{ParseError, Range, Version},
};

use crate::{
    registry::{LegacyShasum, Packument, Release},
    stack::Stack,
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
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum Error {
    /// No version satisfies every range asked for the package (one range
    /// when no version satisfies it alone).
    #[error(
        "no version of {name} satisfies {}",
        crate::separated(.requirements, " and ")
    )]
    Conflict {
        /// The package.
        name: PackageName,
        /// The ranges asked of it.
        requirements: Vec<Requirement>,
    },
    /// A matching release only has a legacy shasum.
    #[error(transparent)]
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

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Conflict { .. } => Details::coded("SOFI0400"),
            Self::LegacyShasum(inner) => inner.details(),
            Self::Dependency { .. } => Details::coded("SOFI0401"),
            Self::Unsettled => Details::coded("SOFI0402"),
        }
    }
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
pub struct Packuments(BTreeMap<PackageName, Arc<Packument>>);

impl Packuments {
    /// The memo with the packument of `name` added.
    #[must_use]
    pub fn with(mut self, name: PackageName, packument: Packument) -> Self {
        self.0.entry(name).insert_entry(Arc::new(packument));
        self
    }

    pub(crate) fn needs_any(&self, names: &BTreeSet<PackageName>) -> bool {
        names.iter().any(|name| !self.0.contains_key(name))
    }

    pub(crate) fn with_if_absent(mut self, name: PackageName, packument: Arc<Packument>) -> Self {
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
    pub release: Arc<Release>,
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
    pub(crate) fn versions(&self) -> impl Iterator<Item = (&PackageName, &Version)> {
        self.0.iter().map(|(name, picked)| (name, &picked.version))
    }

    /// The package `name` of the tree, as picked.
    #[must_use]
    pub fn get(&self, name: &PackageName) -> Option<&ResolvedRelease> {
        self.0.get(name)
    }

    /// Visits each resolved package name and release in name order.
    pub fn iter(&self) -> btree_map::Iter<'_, PackageName, ResolvedRelease> {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a Resolution {
    type Item = (&'a PackageName, &'a ResolvedRelease);
    type IntoIter = btree_map::Iter<'a, PackageName, ResolvedRelease>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The release selected for one package and all requirements currently constraining it.
struct Selection {
    release: ResolvedRelease,
    requirements: Stack<Requirement>,
}

/// Records the conflicting package, its requirements, and the search depth.
struct Conflict {
    depth: usize,
    name: PackageName,
    requirements: Vec<Requirement>,
}

impl Conflict {
    /// Only diagnostics need an owned snapshot in discovery order.
    fn new(depth: usize, name: PackageName, requirements: &Stack<Requirement>) -> Self {
        let mut ordered: Vec<_> = requirements.newest_first().cloned().collect();
        ordered.reverse();
        Self { depth, name, requirements: ordered }
    }

    fn into_error(self, packuments: &Packuments) -> Error {
        let Self { name, requirements, .. } = self;
        let version = packuments
            .0
            .get(&name)
            .and_then(|packument| matching_legacy_version(packument, &requirements));
        match version {
            Some(version) => LegacyShasum(PackageId { name, version }).into(),
            None => Error::Conflict { name, requirements },
        }
    }
}

fn matching_legacy_version(packument: &Packument, requirements: &[Requirement]) -> Option<Version> {
    if packument.shasum_only.is_empty()
        || ordered_releases(packument, None).any(|(version, _)| {
            satisfies_requirements(version, requirements, packument.latest.as_ref())
        })
    {
        return None;
    }
    packument
        .shasum_only
        .iter()
        .rev()
        .find(|version| satisfies_requirements(version, requirements, packument.latest.as_ref()))
        .cloned()
}

fn satisfies_requirements<'a>(
    version: &Version,
    requirements: impl IntoIterator<Item = &'a Requirement>,
    latest: Option<&Version>,
) -> bool {
    requirements.into_iter().all(|requirement| allows(&requirement.range, version, latest))
}

fn allows(range: &Range, version: &Version, latest: Option<&Version>) -> bool {
    range.allows(version) || (range.as_str() == "*" && Some(version) == latest)
}

enum SearchOutcome {
    Solved(Resolution),
    DeadEnd(Conflict),
}

/// Why a search ends before its outcome: missing packuments or an error.
enum SearchStop {
    MissingPackuments(BTreeSet<PackageName>),
    Failed(Error),
}

/// Registry packuments and the versions the resolver should try first.
struct ResolverInputs<'a> {
    packuments: &'a Packuments,
    preferred_versions: &'a PreferredVersions,
}

/// A witness proves viability only; it never changes the order of candidates.
/// Removing a constraint cannot invalidate it. Moving a package back from
/// chosen discards the proof, so the next check starts from all constraints.
#[derive(Default)]
struct Pending<'a> {
    requirements: Stack<Requirement>,
    witness: Option<&'a Version>,
}

/// A package moves between these maps with its requirements. The first pending key
/// is always the next decision; a deep chain never rescans its chosen prefix.
#[derive(Default)]
struct SearchState<'a> {
    pending: BTreeMap<PackageName, Pending<'a>>,
    chosen: BTreeMap<PackageName, Selection>,
    remaining_steps: u32,
    deepest_conflict: Option<Conflict>,
}

impl SearchState<'_> {
    fn push_requirement(&mut self, name: PackageName, requirement: Requirement) {
        let requirements = match self.chosen.get_mut(&name) {
            Some(selection) => &mut selection.requirements,
            None => &mut self.pending.entry(name).or_default().requirements,
        };
        requirements.push(requirement);
    }
}

// DFS discovers ties in diagnostic order. Only a strictly deeper conflict
// can replace the snapshot, which must be captured before undoing a choice.
fn remember_conflict(state: &mut SearchState<'_>, name: &PackageName) -> Result<(), SearchStop> {
    let depth = state.chosen.len();
    if state.deepest_conflict.as_ref().is_some_and(|earlier| earlier.depth >= depth) {
        return Ok(());
    }
    let requirements = state
        .chosen
        .get(name)
        .map(|selection| &selection.requirements)
        .or_else(|| state.pending.get(name).map(|pending| &pending.requirements))
        .ok_or(SearchStop::Failed(Error::Unsettled))?;
    drop(state.deepest_conflict.take());
    state.deepest_conflict = Some(Conflict::new(depth, name.clone(), requirements));
    Ok(())
}

fn choose_release(
    state: &mut SearchState<'_>,
    name: &PackageName,
    release: ResolvedRelease,
) -> Result<Vec<PackageName>, SearchStop> {
    let dependencies = dependency_requirements(name, &release).map_err(SearchStop::Failed)?;
    let requirements = state.pending.remove(name).unwrap_or_default().requirements;
    state.chosen.entry(name.clone()).or_insert(Selection { release, requirements });
    Ok(dependencies
        .into_iter()
        .map(|(dep, requirement)| {
            state.push_requirement(dep.clone(), requirement);
            dep
        })
        .collect())
}

fn undo_choice(
    state: &mut SearchState<'_>,
    name: &PackageName,
    dependency_names: Vec<PackageName>,
) {
    for dep in dependency_names.into_iter().rev() {
        pop_requirement(state, dep);
    }
    if let Some(Selection { requirements, .. }) = state.chosen.remove(name) {
        state.pending.entry(name.clone()).or_insert(Pending { requirements, witness: None });
    }
}

fn pop_requirement(state: &mut SearchState<'_>, dep: PackageName) {
    if let Some(selection) = state.chosen.get_mut(&dep) {
        drop(selection.requirements.pop());
        return;
    }
    let Entry::Occupied(mut entry) = state.pending.entry(dep) else { return };
    drop(entry.get_mut().requirements.pop());
    if entry.get().requirements.newest_first().next().is_none() {
        drop(entry.remove());
    }
}

/// A proof of the next missing package only, never a suspended search.
/// Scoped to one plan pass: its packuments only grow via `with_if_absent`.
pub(crate) struct ChainPrefix {
    root: (PackageName, Requirement),
    next: PackageName,
    range: Range,
}

// Only prove the first candidate with one edge to a previously unseen
// package. No sibling can conflict or be requested. Once that answer is
// present it must satisfy the edge, or we replay from the original roots.
pub(crate) fn missing_chain_dependency(
    prefix: &mut Option<ChainPrefix>,
    requirements: &[(PackageName, Requirement)],
    preferred: &PreferredVersions,
    packuments: &Packuments,
) -> Option<PackageName> {
    let previous = prefix.take();
    let [root] = requirements else { return None };
    // Before the first answer the missing set is exactly this root.
    if packuments.0.is_empty() {
        return Some(root.0.clone());
    }
    // Each choice on this path is distinct, so the memo bounds its cost.
    if !preferred.is_empty() || u32::try_from(packuments.0.len()).ok()? > MAX_STEPS {
        return None;
    }
    let (name, range) = match &previous {
        Some(path) if path.root == *root => (&path.next, &path.range),
        None if packuments.0.len() == 1 => (&root.0, &root.1.range),
        Some(_) | None => return None,
    };
    let packument = packuments.0.get(name)?;
    // Never scan a long release list twice on a miss or a terminal package.
    let (version, release) = ordered_releases(packument, None).next()?;
    if !allows(range, version, packument.latest.as_ref()) {
        return None;
    }
    let mut dependencies = release.dependencies.iter();
    let (next, Ok(requested)) = dependencies.next()? else { return None };
    if dependencies.next().is_some() || packuments.0.contains_key(next) {
        return None;
    }
    let start = previous.map(|path| path.root).unwrap_or_else(|| root.clone());
    *prefix = Some(ChainPrefix { root: start, next: next.clone(), range: requested.clone() });
    Some(next.clone())
}

/// Resolves `requirements` with the available `packuments`, or returns the names
/// of all currently known packages missing a packument.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package_name::PackageName, range::{ParseError, Range}, resolve::{Requirement, Packuments, Requester, resolve_wave}};
/// # use core::ops::ControlFlow;
/// # use std::collections::BTreeSet;
/// # fn main() -> Result<(), ParseError> {
/// let name = "lit".parse::<PackageName>()?;
/// let requirement = Requirement { range: "^3".parse::<Range>()?, by: Requester::Project };
/// let found = resolve_wave(
///     &[(name.clone(), requirement)], &Default::default(), &Packuments::default(),
/// );
/// assert_eq!(found, ControlFlow::Continue(BTreeSet::from([name])));
/// # Ok(())
/// # }
/// ```
pub fn resolve_wave(
    requirements: &[(PackageName, Requirement)],
    preferred_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, BTreeSet<PackageName>> {
    resolve_with_step_limit(MAX_STEPS, requirements, preferred_versions, packuments)
}

fn resolve_with_step_limit(
    remaining_steps: u32,
    requirements: &[(PackageName, Requirement)],
    preferred_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, BTreeSet<PackageName>> {
    let inputs = ResolverInputs { packuments, preferred_versions };
    let initial = SearchState { remaining_steps, ..SearchState::default() };
    let state = requirements.iter().fold(initial, |mut state, (name, requirement)| {
        state.push_requirement(name.clone(), requirement.clone());
        state
    });
    match search(&inputs, state) {
        Ok(SearchOutcome::Solved(resolution)) => ControlFlow::Break(Ok(resolution)),
        Ok(SearchOutcome::DeadEnd(conflict)) => {
            ControlFlow::Break(Err(conflict.into_error(packuments)))
        }
        Err(SearchStop::MissingPackuments(missing)) => ControlFlow::Continue(missing),
        Err(SearchStop::Failed(error)) => ControlFlow::Break(Err(error)),
    }
}

/// Follows `pinned_versions` from `names` and returns all reachable packages,
/// or the names of all pinned packages whose packuments are still needed.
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
    // Track missing packuments alongside visited names to query shared dependencies only once.
    let needs_packument =
        |name: &PackageName| pinned_versions.contains_key(name) && !packuments.0.contains_key(name);
    let mut seen: BTreeMap<_, _> = names.iter().map(|name| (name, needs_packument(name))).collect();
    let pinned_release = |name: &PackageName| {
        let version = pinned_versions.get(name)?;
        packuments.0.get(name)?.releases.get(version)
    };
    let mut level: Vec<_> = names.iter().collect();
    while !level.is_empty() {
        level = level
            .into_iter()
            .filter_map(pinned_release)
            .flat_map(|release| release.dependencies.iter())
            .filter(|(_, range)| range.is_ok())
            .filter_map(|(dep, _)| discover(&mut seen, dep, needs_packument))
            .collect();
    }
    let missing_packuments: BTreeSet<_> =
        seen.iter().filter(|(_, missing)| **missing).map(|(&name, _)| name.clone()).collect();
    if missing_packuments.is_empty() {
        ControlFlow::Break(Ok(seen.into_keys().cloned().collect()))
    } else {
        ControlFlow::Continue(missing_packuments)
    }
}

fn discover<'a>(
    seen: &mut BTreeMap<&'a PackageName, bool>,
    dep: &'a PackageName,
    needs_packument: impl FnOnce(&PackageName) -> bool,
) -> Option<&'a PackageName> {
    let Entry::Vacant(slot) = seen.entry(dep) else { return None };
    slot.insert(needs_packument(dep));
    Some(dep)
}

// Dispatch once per search decision, not once per rejected version.
type NextCandidate<'a> =
    dyn FnMut(&Stack<Requirement>) -> Option<(&'a Version, &'a Arc<Release>)> + 'a;

/// The parent's iterator resumes immediately after its failed release. Frames
/// live on the heap so neither traversal nor dropping a deep branch recurses.
struct SearchFrame<'a> {
    name: PackageName,
    next_candidate: Box<NextCandidate<'a>>,
}

fn require_packuments<'a>(
    inputs: &ResolverInputs<'_>,
    names: impl IntoIterator<Item = &'a PackageName>,
) -> Result<(), SearchStop> {
    let missing: BTreeSet<_> = names
        .into_iter()
        .filter(|name| !inputs.packuments.0.contains_key(*name))
        .cloned()
        .collect();
    if missing.is_empty() { Ok(()) } else { Err(SearchStop::MissingPackuments(missing)) }
}

fn next_frame<'a>(
    inputs: &'a ResolverInputs<'_>,
    state: &SearchState<'_>,
) -> Result<Option<SearchFrame<'a>>, SearchStop> {
    let Some((name, _)) = state.pending.first_key_value() else { return Ok(None) };
    let packument = inputs
        .packuments
        .0
        .get(name)
        .ok_or_else(|| SearchStop::MissingPackuments(BTreeSet::from([name.clone()])))?;
    let mut candidates = ordered_releases(packument, inputs.preferred_versions.get(name));
    let latest = packument.latest.as_ref();
    let next_candidate = move |requirements: &Stack<Requirement>| {
        let fits = |v: &Version| satisfies_requirements(v, requirements.newest_first(), latest);
        candidates.find(|(version, _)| fits(version))
    };
    Ok(Some(SearchFrame { name: name.clone(), next_candidate: Box::new(next_candidate) }))
}

/// A suspended choice and the requirements to undo when returning to it.
struct Decision<'a> {
    frame: SearchFrame<'a>,
    dependencies: Vec<PackageName>,
}

fn search<'a>(
    inputs: &ResolverInputs<'a>,
    mut state: SearchState<'a>,
) -> Result<SearchOutcome, SearchStop> {
    require_packuments(inputs, state.pending.keys())?;
    let mut decisions = Stack::new();
    let mut next = next_frame(inputs, &state)?;
    while let Some(current) = next {
        next = match try_next_release(inputs, &mut state, &mut decisions, current)? {
            ControlFlow::Continue(frame) => frame,
            ControlFlow::Break(conflict) => return Ok(SearchOutcome::DeadEnd(conflict)),
        };
    }
    let releases =
        state.chosen.into_iter().map(|(name, selection)| (name, selection.release)).collect();
    Ok(SearchOutcome::Solved(Resolution(releases)))
}

fn try_next_release<'a, 'data>(
    inputs: &'a ResolverInputs<'data>,
    state: &mut SearchState<'data>,
    decisions: &mut Stack<Decision<'a>>,
    mut current: SearchFrame<'a>,
) -> Result<ControlFlow<Conflict, Option<SearchFrame<'a>>>, SearchStop> {
    // Borrow the restored requirements to avoid cloning two snapshots per decision.
    let requirements =
        &state.pending.get(&current.name).ok_or(SearchStop::Failed(Error::Unsettled))?.requirements;
    let candidate = (current.next_candidate)(requirements);
    let Some((version, release)) = candidate else {
        remember_conflict(state, &current.name)?;
        return backtrack(state, decisions);
    };
    state.remaining_steps =
        state.remaining_steps.checked_sub(1).ok_or(SearchStop::Failed(Error::Unsettled))?;
    let picked = ResolvedRelease { version: version.clone(), release: Arc::clone(release) };
    let dependency_names = choose_release(state, &current.name, picked)?;
    if let Some(name) = first_conflict(inputs, state, &dependency_names) {
        remember_conflict(state, name)?;
        undo_choice(state, &current.name, dependency_names);
        return Ok(ControlFlow::Continue(Some(current)));
    }
    require_packuments(inputs, &dependency_names)?;
    decisions.push(Decision { frame: current, dependencies: dependency_names });
    Ok(ControlFlow::Continue(next_frame(inputs, state)?))
}

fn backtrack<'a>(
    state: &mut SearchState<'_>,
    decisions: &mut Stack<Decision<'a>>,
) -> Result<ControlFlow<Conflict, Option<SearchFrame<'a>>>, SearchStop> {
    let Some(Decision { frame, dependencies }) = decisions.pop() else {
        let conflict = state.deepest_conflict.take().ok_or(SearchStop::Failed(Error::Unsettled))?;
        return Ok(ControlFlow::Break(conflict));
    };
    undo_choice(state, &frame.name, dependencies);
    Ok(ControlFlow::Continue(Some(frame)))
}

/// Preferred first, then latest, then descending versions without duplicates.
fn ordered_releases<'a>(
    packument: &'a Packument,
    preferred: Option<&'a Version>,
) -> impl Iterator<Item = (&'a Version, &'a Arc<Release>)> {
    let latest = packument.latest.as_ref();
    let priority_versions =
        preferred.into_iter().chain(latest.filter(|version| Some(*version) != preferred));
    let remaining_releases = packument
        .releases
        .iter()
        .rev()
        .filter(move |(version, _)| Some(*version) != preferred && Some(*version) != latest);
    priority_versions
        .filter_map(|version| packument.releases.get_key_value(version))
        .chain(remaining_releases)
}

/// Checks chosen releases before pending packages so a known conflict
/// takes precedence over requests for missing packuments.
fn first_conflict<'a, 'deps>(
    inputs: &ResolverInputs<'a>,
    state: &mut SearchState<'a>,
    dependency_names: &'deps [PackageName],
) -> Option<&'deps PackageName> {
    dependency_names
        .iter()
        .find(|dep| selected_conflict(inputs, state, dep))
        .or_else(|| dependency_names.iter().find(|dep| pending_conflict(inputs, state, dep)))
}

fn selected_conflict(
    inputs: &ResolverInputs<'_>,
    state: &SearchState<'_>,
    dep: &PackageName,
) -> bool {
    let Some(Selection { release, requirements }) = state.chosen.get(dep) else { return false };
    let Some(packument) = inputs.packuments.0.get(dep) else { return false };
    let new_requirement = requirements.newest_first().take(1);
    !satisfies_requirements(&release.version, new_requirement, packument.latest.as_ref())
}

fn pending_conflict<'a>(
    inputs: &ResolverInputs<'a>,
    state: &mut SearchState<'a>,
    dep: &PackageName,
) -> bool {
    let Some(pending) = state.pending.get_mut(dep) else { return false };
    let Some(packument) = inputs.packuments.0.get(dep) else { return false };
    let latest = packument.latest.as_ref();
    // Dependencies are unique by name: exactly one requirement was just added.
    let requirements = &pending.requirements;
    if pending.witness.is_some_and(|version| {
        satisfies_requirements(version, requirements.newest_first().take(1), latest)
    }) {
        return false;
    }
    pending.witness = ordered_releases(packument, inputs.preferred_versions.get(dep))
        .map(|(version, _)| version)
        .find(|version| satisfies_requirements(version, requirements.newest_first(), latest));
    pending.witness.is_none()
}

/// What `picked`, the choice for `name`, asks of its dependencies; a range of
/// the release that cannot be read fails when the release is tried.
fn dependency_requirements(
    name: &PackageName,
    picked: &ResolvedRelease,
) -> Result<Requirements, Error> {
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

#[cfg(test)]
mod tests {
    use alloc::{collections::BTreeSet, sync::Arc};
    use core::ops::ControlFlow;
    use std::path::PathBuf;

    use data_encoding::BASE64;
    use rstest::rstest;
    use sofi_types::{
        integrity::Integrity,
        package_name::{PackageId, PackageName},
        range::{ParseError, Range, Version},
        registry_url::TarballUrl,
    };

    use crate::{
        TestResult,
        plan::ResolutionFailure,
        registry::{LegacyShasum, Packument, Release},
        resolve::{
            Error, Packuments, PreferredVersions, Requester, Requirement, Requirements, Resolution,
            ResolvedRelease, resolve_wave, resolve_with_step_limit, tree_of_wave,
        },
    };

    type ResolutionStep = ControlFlow<Result<Resolution, Error>, BTreeSet<PackageName>>;

    /// A packument of `releases` (version, dependencies) whose `latest` tag is
    /// `latest`.
    fn packument(releases: &[(&str, &[(&str, &str)])], latest: &str) -> TestResult<Packument> {
        Ok(Packument {
            releases: releases
                .iter()
                .map(|(version, dependencies)| release(version, dependencies))
                .collect::<TestResult<_>>()?,
            latest: Some(Version::parse(latest)?),
            ..Packument::default()
        })
    }

    /// The release `version` of a test package with `dependencies`.
    fn release(
        version: &str,
        dependencies: &[(&str, &str)],
    ) -> TestResult<(Version, Arc<Release>)> {
        Ok((
            Version::parse(version)?,
            Arc::new(Release {
                dependencies: dependencies
                    .iter()
                    .map(|&(package, range)| Ok((name(package)?, range.parse::<Range>())))
                    .collect::<TestResult<_>>()?,
                tarball: TarballUrl::try_from(format!("https://r/{version}.tgz").as_str())?,
                integrity: format!(
                    "sha512-{}",
                    BASE64.encode(format!("{version:\0<64}").as_bytes())
                )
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

    fn name(text: &str) -> TestResult<PackageName> {
        Ok(text.parse::<PackageName>()?)
    }

    fn packument_of(package: &str) -> TestResult<Packument> {
        let (_, releases, latest) = REGISTRY
            .iter()
            .find(|(package_name, ..)| *package_name == package)
            .ok_or_else(|| format!("{package} is not in the test registry"))?;
        packument(releases, latest)
    }

    /// Adds one package from the test registry to the resolver’s packuments.
    fn with_packument(packuments: Packuments, package: &&str) -> TestResult<Packuments> {
        Ok(packuments.with(name(package)?, packument_of(package)?))
    }

    /// Every packument of the test registry.
    fn registry_packuments() -> TestResult<Packuments> {
        REGISTRY.iter().map(|(package, ..)| package).try_fold(Packuments::default(), with_packument)
    }

    /// Builds a project requirement for `package`.
    fn root(&(package, range): &(&str, &str)) -> TestResult<(PackageName, Requirement)> {
        Ok((name(package)?, requirement(range, Requester::Project)?))
    }

    fn requirements(requests: &[(&str, &str)]) -> TestResult<Requirements> {
        requests.iter().map(root).collect()
    }

    fn preferred_versions(versions: &[(&str, &str)]) -> TestResult<PreferredVersions> {
        versions
            .iter()
            .map(|&(package, version)| Ok((name(package)?, Version::parse(version)?)))
            .collect()
    }

    /// The finished search that picks each `(package, version)` of the registry.
    fn resolved_versions(picks: &[(&str, &str)]) -> TestResult<ResolutionStep> {
        Ok(ControlFlow::Break(Ok(Resolution(picks.iter().map(pick).collect::<TestResult<_>>()?))))
    }

    /// The release `version` of `package` in the registry, picked.
    fn pick(&(package, version): &(&str, &str)) -> TestResult<(PackageName, ResolvedRelease)> {
        let version = Version::parse(version)?;
        let release = packument_of(package)?.releases.get(&version).cloned();
        let release =
            release.ok_or_else(|| format!("{package}@{version} is not in the registry"))?;
        Ok((name(package)?, ResolvedRelease { version, release }))
    }

    fn missing_packuments(packages: &[&str]) -> TestResult<ResolutionStep> {
        Ok(ControlFlow::Continue(
            packages.iter().map(|package| name(package)).collect::<TestResult<_>>()?,
        ))
    }

    /// `resolve_wave` of the project's `requests` with the `preferred` versions and
    /// every packument in the test registry.
    fn settle(requests: &[(&str, &str)], preferred: &[(&str, &str)]) -> TestResult<ResolutionStep> {
        Ok(resolve_wave(
            &requirements(requests)?,
            &preferred_versions(preferred)?,
            &registry_packuments()?,
        ))
    }

    /// What `resolve_wave` of `requests` answers with no packument, then after
    /// each packument of `names` is added in turn.
    fn responses(requests: &[(&str, &str)], names: &[&str]) -> TestResult<Vec<ResolutionStep>> {
        let requirements = requirements(requests)?;
        let first =
            |count| names.iter().take(count).try_fold(Packuments::default(), with_packument);
        let preferred = PreferredVersions::new();
        (0..=names.len())
            .map(|count| Ok(resolve_wave(&requirements, &preferred, &first(count)?)))
            .collect()
    }

    fn requirement(range: &str, by: Requester) -> TestResult<Requirement> {
        Ok(Requirement { range: range.parse::<Range>()?, by })
    }

    fn by(package: &str, version: &str) -> TestResult<Requester> {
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
            Packument::new([(version, Arc::clone(&release))].into(), BTreeSet::new(), None);
        let packages = Packuments::default().with(package.clone(), registry);
        let roots = requirements(&[("lib", "^1")])?;
        let tree =
            resolve_wave(&roots, &PreferredVersions::new(), &packages).break_value().unwrap()?;
        assert!(Arc::ptr_eq(&tree.get(&package).unwrap().release, &release));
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
        let error = search(&requirements(&[("app", "1.1.0")])?).break_value().unwrap().unwrap_err();
        assert_eq!(error, legacy.into());
        assert_eq!(crate::diagnostics::Diagnostic::code(&error).unwrap(), "SOFI0318");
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
            missing_packuments(&["app"])?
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
            .map(|packages| missing_packuments(packages))
            .chain([resolved_versions(picks)])
            .collect::<TestResult<Vec<_>>>()?;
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
    fn conflicting_requirements_keep_root_order() -> TestResult {
        let first = root(&("lib", "^1"))?;
        let roots: Requirements = core::iter::once(first)
            .chain(core::iter::repeat_n(root(&("lib", "*"))?, 8192))
            .chain([root(&("lib", "^2"))?])
            .collect();
        let result = resolve_wave(&roots, &PreferredVersions::new(), &registry_packuments()?);
        let expected = roots.into_iter().map(|(_, requirement)| requirement).collect();
        assert_eq!(
            result,
            ControlFlow::Break(Err(Error::Conflict { name: name("lib")?, requirements: expected }))
        );
        Ok(())
    }

    #[test]
    fn rollback_restores_latest_even_when_an_older_version_still_fits() -> TestResult {
        let first = packument(&[("1.0.0", &[("runtime", "*")])], "1.0.0")?;
        let second = packument(
            &[
                ("2.0.0", &[("runtime", "^1"), ("unknown", "*"), ("z", "^2")]),
                ("1.0.0", &[("runtime", "*")]),
            ],
            "2.0.0",
        )?;
        let runtime = packument(&[("1.0.0", &[]), ("2.0.0-rc.1", &[])], "2.0.0-rc.1")?;
        let registry = Packuments::default()
            .with(name("a")?, first)
            .with(name("b")?, second)
            .with(name("runtime")?, runtime)
            .with(name("z")?, packument(&[("1.0.0", &[])], "1.0.0")?);
        let roots = requirements(&[("a", "*"), ("b", "*")])?;
        let resolve =
            |steps| resolve_with_step_limit(steps, &roots, &PreferredVersions::new(), &registry);
        assert_eq!(resolve(3), ControlFlow::Break(Err(Error::Unsettled)));
        let tree = resolve(4).break_value().ok_or("unexpected missing package")??;
        assert_eq!(
            crate::pin::Pins::from(&tree).versions(),
            preferred_versions(&[("a", "1.0.0"), ("b", "1.0.0"), ("runtime", "2.0.0-rc.1")])?
        );
        Ok(())
    }

    #[test]
    fn converging_dependencies_report_the_last_wipeout_in_discovery_order() -> TestResult {
        const PLUGINS: u32 = 256;
        let plugins: Vec<_> = (0..PLUGINS).map(|i| format!("plugin-{i:03}")).collect();
        let runtime = packument(&[("1.0.0", &[]), ("2.0.0", &[])], "2.0.0")?;
        let initial = Packuments::default().with(name("runtime")?, runtime);
        let package = packument(&[("1.0.0", &[("runtime", "*")])], "1.0.0")?;
        let add_plugin =
            |memo: Packuments, plugin| name(plugin).map(|key| memo.with(key, package.clone()));
        let registry = plugins.iter().map(String::as_str).try_fold(initial, add_plugin)?;
        let last = packument(&[("1.0.0", &[("runtime", "^2"), ("unknown", "*")])], "1.0.0")?;
        let registry = registry.with(name("reject")?, last);
        let requests: Vec<_> = plugins
            .iter()
            .map(|p| (p.as_str(), "*"))
            .chain([("reject", "*"), ("runtime", "^1")])
            .collect();
        let roots = requirements(&requests)?;
        let resolve =
            |steps| resolve_with_step_limit(steps, &roots, &PreferredVersions::new(), &registry);
        assert_eq!(resolve(PLUGINS), ControlFlow::Break(Err(Error::Unsettled)));
        let expected = core::iter::once(requirement("^1", Requester::Project))
            .chain(plugins.iter().map(|plugin| requirement("*", by(plugin, "1.0.0")?)))
            .chain([requirement("^2", by("reject", "1.0.0")?)])
            .collect::<TestResult<_>>()?;
        assert_eq!(
            resolve(PLUGINS + 1),
            ControlFlow::Break(Err(Error::Conflict {
                name: name("runtime")?,
                requirements: expected,
            }))
        );
        Ok(())
    }

    const DEPTH: u32 = 4096;

    fn cycle_node(memo: Packuments, index: u32) -> TestResult<Packuments> {
        let next = format!("p{}", (index + 1) % DEPTH);
        let package = packument(&[("1.0.0", &[(&next, "*")])], "1.0.0")?;
        Ok(memo.with(name(&format!("p{index}"))?, package))
    }

    #[test]
    fn deep_cycle_resolves_and_traverses_pins_at_the_exact_budget() -> TestResult {
        let registry = (0..DEPTH).try_fold(Packuments::default(), cycle_node)?;
        let roots = requirements(&[("p0", "*")])?;
        let resolve =
            |steps| resolve_with_step_limit(steps, &roots, &PreferredVersions::new(), &registry);
        assert_eq!(resolve(DEPTH - 1), ControlFlow::Break(Err(Error::Unsettled)));
        let solution = resolve(DEPTH).break_value().ok_or("unexpected missing package")??;
        let pins: PreferredVersions =
            solution.0.into_iter().map(|(name, picked)| (name, picked.version)).collect();
        assert_eq!(pins.len(), usize::try_from(DEPTH)?);
        assert_eq!(
            tree_of_wave(&BTreeSet::from([name("p0")?]), &pins, &registry),
            ControlFlow::Break(Ok(pins.into_keys().collect()))
        );
        Ok(())
    }

    #[test]
    fn deeper_cycle_conflict_excludes_the_rejected_self_dependency() -> TestResult {
        let parent = packument(&[("1.0.0", &[("b", "*")]), ("2.0.0", &[("a", "^3")])], "2.0.0")?;
        let child = packument(&[("1.0.0", &[("a", "^2")])], "1.0.0")?;
        let registry = Packuments::default().with(name("a")?, parent).with(name("b")?, child);
        let roots = requirements(&[("a", "*")])?;
        let expected = expected_conflict("a", &[("*", None), ("^2", Some(("b", "1.0.0")))])?;
        assert_eq!(
            resolve_with_step_limit(3, &roots, &PreferredVersions::new(), &registry),
            ControlFlow::Break(Err(expected))
        );
        Ok(())
    }

    #[test]
    fn selected_conflict_precedes_an_earlier_pending_conflict_and_missing_package() -> TestResult {
        let leaf = packument(&[("1.0.0", &[])], "1.0.0")?;
        let next = packument(&[("1.0.0", &[("a", "^2"), ("missing", "*"), ("s", "^2")])], "1.0.0")?;
        let registry = Packuments::default()
            .with(name("a")?, leaf.clone())
            .with(name("s")?, leaf)
            .with(name("t")?, next);
        let roots = requirements(&[("s", "*"), ("t", "*")])?;
        let expected = expected_conflict("s", &[("*", None), ("^2", Some(("t", "1.0.0")))])?;
        assert_eq!(
            resolve_with_step_limit(2, &roots, &PreferredVersions::new(), &registry),
            ControlFlow::Break(Err(expected))
        );
        Ok(())
    }

    #[test]
    fn tied_conflicts_keep_the_first_branch_and_requirement_order() -> TestResult {
        let parent = packument(
            &[("1.0.0", &[("b", "*"), ("z", "^1")]), ("2.0.0", &[("b", "*"), ("z", "^2")])],
            "2.0.0",
        )?;
        let child = packument(&[("1.0.0", &[("missing", "*"), ("z", "^3")])], "1.0.0")?;
        let registry = Packuments::default()
            .with(name("a")?, parent)
            .with(name("b")?, child)
            .with(name("z")?, packument_of("c")?);
        let roots = requirements(&[("a", "*"), ("z", "*"), ("z", ">=1")])?;
        let expected = expected_conflict(
            "z",
            &[
                ("*", None),
                (">=1", None),
                ("^2", Some(("a", "2.0.0"))),
                ("^3", Some(("b", "1.0.0"))),
            ],
        )?;
        assert_eq!(
            resolve_with_step_limit(4, &roots, &PreferredVersions::new(), &registry),
            ControlFlow::Break(Err(expected))
        );
        Ok(())
    }

    #[test]
    fn the_search_gives_up_when_its_step_budget_is_spent() -> TestResult {
        assert_eq!(
            resolve_with_step_limit(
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

        let result = resolve_with_step_limit(5, &roots, &preferred, &registry);

        assert_eq!(
            result,
            resolved_versions(&[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")]).unwrap()
        );
    }

    fn app_packument<'a>(
        stable: &[(&'a str, &'a str)],
        latest: &[(&'a str, &'a str)],
        include_stable: bool,
    ) -> TestResult<Packument> {
        let releases: Vec<_> =
            [Some(("2.0.0", latest)), include_stable.then_some(("1.0.0", stable))]
                .into_iter()
                .flatten()
                .collect();
        packument(&releases, "2.0.0")
    }

    fn wide_backtrack_fixture(
        include_stable: bool,
    ) -> TestResult<(Packuments, Requirements, PreferredVersions)> {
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
            .collect::<TestResult<PreferredVersions>>()?;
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
            Some(steps) => {
                resolve_with_step_limit(steps, &roots, &PreferredVersions::new(), &registry)
            }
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
        let conflict =
            resolve_with_step_limit(1, &roots, &PreferredVersions::new(), &dead_registry);
        assert_eq!(
            conflict,
            ControlFlow::Break(Err(Error::Conflict {
                name: name("runtime")?,
                requirements: vec![
                    requirement("^1", Requester::Project)?,
                    requirement("^2", by("app", "2.0.0")?)?
                ],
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

    fn to_requester(who: Option<(&str, &str)>) -> TestResult<Requester> {
        who.map(|(pkg, ver)| by(pkg, ver)).unwrap_or(Ok(Requester::Project))
    }

    fn expected_conflict(
        package: &str,
        ranges: &[(&str, Option<(&str, &str)>)],
    ) -> TestResult<Error> {
        let requirements = ranges
            .iter()
            .map(|&(range, who)| requirement(range, to_requester(who)?))
            .collect::<TestResult<_>>()?;
        Ok(Error::Conflict { name: name(package)?, requirements })
    }

    #[rstest]
    #[case::disjoint_branches(
        &[("a", "^2"), ("b", "*")],
        expected_conflict("c", &[("^2", Some(("a", "2.0.0"))), ("^1", Some(("b", "1.0.0")))])?,
        "no version of c satisfies ^2 asked by a@2.0.0 and ^1 asked by b@1.0.0",
        ("SOFI0400", None),
    )]
    #[case::project_vs_dependency(
        &[("lib", "^1.1.0"), ("util", "^1")],
        expected_conflict("lib", &[("^1.1.0", None), ("^2", Some(("util", "1.0.0")))])?,
        "no version of lib satisfies ^1.1.0 asked by the project and ^2 asked by util@1.0.0",
        ("SOFI0400", None),
    )]
    #[case::unsatisfied_range(
        &[("lib", "^9")],
        expected_conflict("lib", &[("^9", None)])?,
        "no version of lib satisfies ^9 asked by the project",
        ("SOFI0400", None),
    )]
    #[case::bad_dependency_range(
        &[("odd", "*")],
        Error::Dependency {
            by: by("odd", "1.0.0")?,
            dependency: "lib".to_owned(),
            source: ParseError::Range { text: "banana".to_owned() },
        },
        "odd@1.0.0 has a dependency lib that cannot be read",
        ("SOFI0401", Some("banana is not an npm range")),
    )]
    #[case::workspace_dependency_failure(
        &[("ws", "^2")],
        Error::Dependency {
            by: by("ws", "2.0.0")?,
            dependency: "x".to_owned(),
            source: ParseError::Range { text: "workspace:*".to_owned() },
        },
        "ws@2.0.0 has a dependency x that cannot be read",
        ("SOFI0401", Some("workspace:* is not an npm range")),
    )]
    fn resolution_errors_name_package_requesters_and_causes(
        #[case] reqs: &[(&str, &str)],
        #[case] error: Error,
        #[case] message: &str,
        #[case] diagnostic: (&str, Option<&str>),
    ) -> TestResult {
        let (code, cause) = diagnostic;
        assert_eq!(error.to_string(), message);
        assert_eq!(core::error::Error::source(&error).map(ToString::to_string).as_deref(), cause);
        let actual = settle(reqs, &[])?.break_value().unwrap().unwrap_err();
        assert_eq!(actual, error);
        let failure = ResolutionFailure::from(actual);
        assert_eq!(crate::diagnostics::Diagnostic::code(&failure).unwrap(), code);
        Ok(())
    }

    #[test]
    fn workspace_dependency_fails_only_the_tree_that_reaches_it_and_unknown_asks_packument()
    -> TestResult {
        assert_eq!(
            settle(&[("ws", "^1")], &[])?,
            resolved_versions(&[("ws", "1.0.0"), ("lib", "1.2.0")])?
        );
        assert_eq!(settle(&[("nope", "*")], &[])?, missing_packuments(&["nope"])?);
        Ok(())
    }

    #[test]
    fn a_library_asks_by_its_path() -> TestResult {
        let by = Requester::Library { path: PathBuf::from("../kit") };
        assert_eq!(requirement("^1", by)?.to_string(), "^1 asked by the library at ../kit");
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
        let roots: BTreeSet<_> = root_names.iter().map(|n| name(n)).collect::<TestResult<_>>()?;
        let pinned = preferred_versions(pins)?;
        let packuments = if cyclic {
            let releases = packument(&[("1.0.0", &[("a", "*"), ("b", "*")])], "1.0.0")?;
            Packuments::default().with(name("a")?, releases)
        } else {
            registry_packuments()?
        };
        let expected: BTreeSet<_> = expected.iter().map(|n| name(n)).collect::<TestResult<_>>()?;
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
        let roots: BTreeSet<_> = root_names.iter().map(|n| name(n)).collect::<TestResult<_>>()?;
        let pinned = preferred_versions(pins)?;
        let packuments = present.iter().try_fold(Packuments::default(), with_packument)?;
        let missing: BTreeSet<_> = missing.iter().map(|n| name(n)).collect::<TestResult<_>>()?;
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
    fn backtracking_leaves_no_requirements_from_rejected_branches() -> TestResult {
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
        Ok(())
    }
}
