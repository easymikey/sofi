//! Version resolution: from root requests (`name`, npm range) to one exact
//! version per package of the whole dependency tree, as the pins to write.
//! Pure: a packument the search has not been given stops it with
//! `ControlFlow::Continue(name)`, and the caller adds it and asks again; `Break` carries the result.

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

/// Why a search ends before its outcome: a packument it lacks, or an error.
enum Stop {
    Request(PackageName),
    Failed(Error),
}

/// The steps left and the outcome, or why the search stopped.
type SearchResult = Result<(u32, Outcome), Stop>;

/// Registry packuments and the versions the resolver should try first.
struct ResolverInputs<'a> {
    packuments: &'a Packuments,
    preferred_versions: &'a PreferredVersions,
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

fn resolve_within(
    remaining_steps: u32,
    requirements: &[(PackageName, Requirement)],
    preferred_versions: &PreferredVersions,
    packuments: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, PackageName> {
    let inputs = ResolverInputs { packuments, preferred_versions };
    match search(
        &inputs,
        remaining_steps,
        &BTreeMap::new(),
        &merge_requirements(BTreeMap::new(), requirements.iter().cloned()),
    ) {
        Ok((_, Outcome::Solved(entries))) => ControlFlow::Break(Ok(Resolution(entries))),
        Ok((_, Outcome::DeadEnd(conflict))) => {
            ControlFlow::Break(Err(conflict.into_error(packuments)))
        }
        Err(Stop::Request(name)) => ControlFlow::Continue(name),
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
    let inputs = ResolverInputs { preferred_versions: pinned_versions, packuments };
    let mut seen = names.clone(); // mut: record each dependency when it enters the queue.
    let mut todo: VecDeque<_> = names.iter().collect(); // mut: visit names in discovery order.
    let missing = core::iter::from_fn(|| {
        Some(queue_dependencies(todo.pop_front()?, &inputs, &mut seen, &mut todo))
    })
    .find_map(Result::err);
    match missing {
        Some(name) => ControlFlow::Continue(name),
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
fn search(
    inputs: &ResolverInputs<'_>,
    remaining_steps: u32,
    chosen: &SelectedReleases,
    requirements_by_package: &RequirementsByPackage,
) -> SearchResult {
    match requirements_by_package.iter().find(|(name, _)| !chosen.contains_key(*name)) {
        None => Ok((remaining_steps, Outcome::Solved(chosen.clone()))),
        Some((name, requirements)) => choose_release(
            &PackageChoice { inputs, chosen, requirements_by_package, name },
            remaining_steps,
            requirements,
        ),
    }
}

/// The resolver inputs, chosen versions and accumulated asks when picking a version for `name`.
struct PackageChoice<'a> {
    inputs: &'a ResolverInputs<'a>,
    chosen: &'a SelectedReleases,
    requirements_by_package: &'a RequirementsByPackage,
    name: &'a PackageName,
}

/// Tries the versions of `step.name` that satisfy `requirements` in turn; a dead
/// end comes back as the deepest conflict met.
fn choose_release(
    step: &PackageChoice<'_>,
    remaining_steps: u32,
    requirements: &[Requirement],
) -> SearchResult {
    let packument =
        step.inputs.packuments.0.get(step.name).ok_or_else(|| Stop::Request(step.name.clone()))?;
    let initial_conflict = Conflict {
        depth: step.chosen.len(),
        name: step.name.clone(),
        requirements: requirements.to_vec(),
    };
    let attempts =
        candidates(requirements, packument, step.inputs.preferred_versions.get(step.name))
            .try_fold((remaining_steps, initial_conflict), |(left, best), candidate| {
                attempt(step, left, best, candidate)
            });
    match attempts {
        ControlFlow::Break(result) => result,
        ControlFlow::Continue((left, best)) => Ok((left, Outcome::DeadEnd(best))),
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

/// Chooses `candidate` for `name` and searches on. `Continue` is a dead end (the
/// deeper conflict of it and `best`), `Break` the end of the whole search.
fn attempt(
    step: &PackageChoice<'_>,
    remaining_steps: u32,
    best: Conflict,
    candidate: (&Version, &Rc<Release>),
) -> ControlFlow<SearchResult, (u32, Conflict)> {
    remaining_steps
        .checked_sub(1)
        .map(|left| descend(step, left, best, candidate))
        .unwrap_or(ControlFlow::Break(Err(Stop::Failed(Error::Unsettled))))
}

fn descend(
    step: &PackageChoice<'_>,
    remaining_steps: u32,
    best: Conflict,
    (version, release): (&Version, &Rc<Release>),
) -> ControlFlow<SearchResult, (u32, Conflict)> {
    let picked = ResolvedRelease { version: version.clone(), release: Rc::clone(release) };
    let dependencies = match dependency_requirements(step.name, &picked) {
        Ok(dependencies) => dependencies,
        Err(error) => return ControlFlow::Break(Err(Stop::Failed(error))),
    };
    let mut chosen = step.chosen.clone(); // mut: add this pick only to its own branch.
    #[expect(clippy::disallowed_methods, reason = "insert one pick into the branch snapshot")]
    drop(chosen.insert(step.name.clone(), picked));
    match search_with_dependencies(step, remaining_steps, &chosen, dependencies) {
        Ok((left, Outcome::DeadEnd(conflict))) => {
            ControlFlow::Continue((left, deeper(best, conflict)))
        }
        result => ControlFlow::Break(result),
    }
}

/// Reuse the parent requirements for leaves; only new asks need a branch snapshot.
fn search_with_dependencies(
    step: &PackageChoice<'_>,
    remaining_steps: u32,
    chosen: &SelectedReleases,
    dependencies: Requirements,
) -> SearchResult {
    if dependencies.is_empty() {
        return search(step.inputs, remaining_steps, chosen, step.requirements_by_package);
    }
    let violated = dependencies.iter().find_map(|(name, ask)| {
        let (name, picked) = chosen.get_key_value(name)?;
        (!ask.range.allows(&picked.version)).then_some(name)
    });
    let merged = merge_requirements(step.requirements_by_package.clone(), dependencies);
    if let Some(name) = violated {
        let conflict = Conflict {
            depth: chosen.len(),
            name: name.clone(),
            requirements: merged.get(name).cloned().unwrap_or_default(),
        };
        return Ok((remaining_steps, Outcome::DeadEnd(conflict)));
    }
    search(step.inputs, remaining_steps, chosen, &merged)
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
}
