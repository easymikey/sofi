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
    registry::{Packument, Release},
};

/// How many versions the search tries before it gives up, so an unsatisfiable range ends.
const MAX_STEPS: u32 = 10_000;

/// An exact version per package, as `[pins]` holds them.
pub type Preferences = BTreeMap<PackageName, Version>;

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
/// let known = Packuments::default()
///     .with("lit".parse::<PackageName>()?, Packument { releases: Default::default(), latest: None });
/// # let _ = known;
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
pub struct Picked {
    /// The version picked.
    pub version: Version,
    /// That version's release.
    pub release: Rc<Release>,
}

impl Picked {
    fn pin(&self) -> Pin {
        Pin { version: self.version.clone(), integrity: self.release.integrity.clone() }
    }
}

/// The resolved tree: the version picked for each package.
#[derive(Debug, PartialEq)]
pub struct Resolution(BTreeMap<PackageName, Picked>);

impl From<&Resolution> for Pins {
    fn from(resolution: &Resolution) -> Self {
        resolution.0.iter().map(|(name, picked)| (name.clone(), picked.pin())).collect()
    }
}

impl Resolution {
    /// The package `name` of the tree, as picked.
    #[must_use]
    pub fn get(&self, name: &PackageName) -> Option<&Picked> {
        self.0.get(name)
    }
}

type Entries = BTreeMap<PackageName, Picked>;

/// The ranges asked of each package so far, in the order they were made.
type ByPackage = BTreeMap<PackageName, Vec<Requirement>>;

/// A package no version of which satisfies its asks, and how many packages
/// were chosen when that showed.
struct Conflict {
    depth: usize,
    name: PackageName,
    requirements: Vec<Requirement>,
}

enum Outcome {
    Solved(Entries),
    DeadEnd(Conflict),
}

/// Why a search ends before its outcome: a packument it lacks, or an error.
enum Stop {
    Request(PackageName),
    Failed(Error),
}

/// The steps left and the outcome, or why the search stopped.
type Searched = Result<(u32, Outcome), Stop>;

/// What every step of one search reads: the packuments and the preferences to keep.
struct Given<'a> {
    known: &'a Packuments,
    preferences: &'a Preferences,
}

/// Resolves `requirements` (package name, range asked and by whom) with the
/// packuments in `known`, or names the first packument it lacks.
///
/// One version per package, found by depth-first search: the packages in name
/// order, the versions of each that satisfy every range asked for it so far,
/// the version in `preferences` first, then `latest`, then the highest. A choice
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
    preferences: &Preferences,
    known: &Packuments,
) -> ControlFlow<Result<Resolution, Error>, PackageName> {
    resolve_within(MAX_STEPS, requirements, &Given { known, preferences })
}

fn resolve_within(
    steps: u32,
    requirements: &[(PackageName, Requirement)],
    given: &Given<'_>,
) -> ControlFlow<Result<Resolution, Error>, PackageName> {
    match search(given, steps, &BTreeMap::new(), &with_asks(&BTreeMap::new(), requirements)) {
        Ok((_, Outcome::Solved(entries))) => ControlFlow::Break(Ok(Resolution(entries))),
        Ok((_, Outcome::DeadEnd(Conflict { name, requirements, .. }))) => {
            ControlFlow::Break(Err(Error::Conflict { name, requirements }))
        }
        Err(Stop::Request(name)) => ControlFlow::Continue(name),
        Err(Stop::Failed(error)) => ControlFlow::Break(Err(error)),
    }
}

/// `names` and every package reachable from them through the releases
/// `preferences` names; a package without a pin is in the tree but leads nowhere.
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
    preferences: &Preferences,
    known: &Packuments,
) -> ControlFlow<Result<BTreeSet<PackageName>, Error>, PackageName> {
    let given = Given { known, preferences };
    let mut seen = names.clone(); // mut: record each dependency when it enters the queue.
    let mut todo: VecDeque<_> = names.iter().collect(); // mut: visit names in discovery order.
    let missing = core::iter::from_fn(|| {
        Some(queue_dependencies(todo.pop_front()?, &given, &mut seen, &mut todo))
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
    given: &Given<'a>,
    seen: &mut BTreeSet<PackageName>,
    todo: &mut VecDeque<&'a PackageName>,
) -> Result<(), PackageName> {
    let Some(version) = given.preferences.get(name) else { return Ok(()) };
    let packument = given.known.0.get(name).ok_or_else(|| name.clone())?;
    let Some(release) = packument.releases.get(version) else { return Ok(()) };
    let dependencies = release.dependencies.iter().filter_map(|(dependency, range)| {
        (range.is_ok() && seen.insert(dependency.clone())).then_some(dependency)
    });
    todo.extend(dependencies);
    Ok(())
}

/// Chooses a version for the first package asked for and not chosen yet, then
/// for the rest; a dead end comes back as the deepest conflict met.
fn search(given: &Given<'_>, steps: u32, chosen: &Entries, asks: &ByPackage) -> Searched {
    match asks.iter().find(|(name, _)| !chosen.contains_key(*name)) {
        None => Ok((steps, Outcome::Solved(chosen.clone()))),
        Some((name, wanted)) => choose(&Step { given, chosen, asks, name }, steps, wanted),
    }
}

/// Where the search stands when it picks a version for `name`: what it was
/// `given`, the versions `chosen` so far and every ask made so far.
struct Step<'a> {
    given: &'a Given<'a>,
    chosen: &'a Entries,
    asks: &'a ByPackage,
    name: &'a PackageName,
}

/// Tries the versions of `step.name` that satisfy `wanted` in turn; a dead
/// end comes back as the deepest conflict met.
fn choose(step: &Step<'_>, steps: u32, wanted: &[Requirement]) -> Searched {
    let packument =
        step.given.known.0.get(step.name).ok_or_else(|| Stop::Request(step.name.clone()))?;
    let stuck = Conflict {
        depth: step.chosen.len(),
        name: step.name.clone(),
        requirements: wanted.to_vec(),
    };
    let tried = candidates(wanted, packument, step.given.preferences.get(step.name))
        .try_fold((steps, stuck), |(left, best), option| attempt(step, left, best, option));
    match tried {
        ControlFlow::Break(done) => done,
        ControlFlow::Continue((left, best)) => Ok((left, Outcome::DeadEnd(best))),
    }
}

/// The versions of `packument` that satisfy every ask: `preferred`, then
/// `latest`, then the rest from the highest down. An ask of `*` takes
/// `latest` even when it is a prerelease, which `*` leaves out, as npm does.
fn candidates<'a>(
    asks: &'a [Requirement],
    packument: &'a Packument,
    preferred: Option<&'a Version>,
) -> impl Iterator<Item = (&'a Version, &'a Rc<Release>)> {
    let fits = move |version: &&Version| asks.iter().all(|ask| ask.range.allows(version));
    let preferred = preferred.filter(fits);
    let latest = packument.latest.as_ref();
    let tagged = preferred.into_iter().chain(latest.into_iter().filter(move |version| {
        Some(*version) != preferred
            && asks.iter().all(|ask| ask.range.as_str() == "*" || ask.range.allows(version))
    }));
    let rest = packument.releases.iter().rev().filter(move |(version, _)| {
        Some(*version) != preferred && Some(*version) != latest && fits(version)
    });
    tagged.filter_map(|version| packument.releases.get_key_value(version)).chain(rest)
}

/// Chooses `option` for `name` and searches on. `Continue` is a dead end (the
/// deeper conflict of it and `best`), `Break` the end of the whole search.
fn attempt(
    step: &Step<'_>,
    steps: u32,
    best: Conflict,
    option: (&Version, &Rc<Release>),
) -> ControlFlow<Searched, (u32, Conflict)> {
    steps
        .checked_sub(1)
        .map(|left| descend(step, left, best, option))
        .unwrap_or(ControlFlow::Break(Err(Stop::Failed(Error::Unsettled))))
}

fn descend(
    step: &Step<'_>,
    steps: u32,
    best: Conflict,
    (version, release): (&Version, &Rc<Release>),
) -> ControlFlow<Searched, (u32, Conflict)> {
    let picked = Picked { version: version.clone(), release: Rc::clone(release) };
    let requests = requests(step.name, &picked);
    let chosen: Entries = step
        .chosen
        .iter()
        .map(|(other, kept)| (other.clone(), kept.clone()))
        .chain([(step.name.clone(), picked)])
        .collect();
    let checked = requests.map(|requests| {
        let asks = with_asks(step.asks, &requests);
        let conflict = violation(&chosen, &requests, &asks);
        (asks, conflict)
    });
    match checked {
        Err(error) => ControlFlow::Break(Err(Stop::Failed(error))),
        Ok((_, Some(conflict))) => ControlFlow::Continue((steps, deeper(best, conflict))),
        Ok((asks, None)) => match search(step.given, steps, &chosen, &asks) {
            Ok((left, Outcome::DeadEnd(conflict))) => {
                ControlFlow::Continue((left, deeper(best, conflict)))
            }
            done => ControlFlow::Break(done),
        },
    }
}

/// What `picked`, the choice for `name`, asks of its dependencies; a range of
/// the release that cannot be read fails when the release is tried.
fn requests(name: &PackageName, picked: &Picked) -> Result<Vec<(PackageName, Requirement)>, Error> {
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

/// `asks` with `more` added, each package's asks in the order they were made.
fn with_asks(asks: &ByPackage, more: &[(PackageName, Requirement)]) -> ByPackage {
    asks.keys()
        .chain(more.iter().map(|(name, _)| name))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|name| {
            (
                name.clone(),
                asks.get(name)
                    .into_iter()
                    .flatten()
                    .cloned()
                    .chain(
                        more.iter().filter(|(asked, _)| asked == name).map(|(_, ask)| ask.clone()),
                    )
                    .collect(),
            )
        })
        .collect()
}

/// The conflict of a package already chosen whose version fails one of the
/// new `requests`, if any.
fn violation(
    chosen: &Entries,
    requests: &[(PackageName, Requirement)],
    asks: &ByPackage,
) -> Option<Conflict> {
    requests
        .iter()
        .find(|(name, ask)| {
            chosen.get(name).is_some_and(|picked| !ask.range.allows(&picked.version))
        })
        .map(|(name, _)| Conflict {
            depth: chosen.len(),
            name: name.clone(),
            requirements: asks.get(name).cloned().unwrap_or_default(),
        })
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
            .find(|(known, ..)| *known == package)
            .ok_or_else(|| format!("{package} is not in the test registry"))?;
        packument(releases, latest)
    }

    /// `known` with the packument of `package` added.
    fn with_packument(known: Packuments, package: &&str) -> Fallible<Packuments> {
        Ok(known.with(name(package)?, packument_of(package)?))
    }

    /// Every packument of the test registry.
    fn everything() -> Fallible<Packuments> {
        REGISTRY.iter().map(|(package, ..)| package).try_fold(Packuments::default(), with_packument)
    }

    /// The project's ask of `range` for `package`.
    fn root(&(package, range): &(&str, &str)) -> Fallible<(PackageName, Requirement)> {
        Ok((name(package)?, ask(range, Requester::Project)?))
    }

    fn requirements(requests: &[(&str, &str)]) -> Fallible<Requirements> {
        requests.iter().map(root).collect()
    }

    fn preferences(versions: &[(&str, &str)]) -> Fallible<Preferences> {
        versions
            .iter()
            .map(|&(package, version)| Ok((name(package)?, Version::parse(version)?)))
            .collect()
    }

    /// The finished search that picks each `(package, version)` of the registry.
    fn done(
        picks: &[(&str, &str)],
    ) -> Fallible<ControlFlow<Result<Resolution, Error>, PackageName>> {
        Ok(ControlFlow::Break(Ok(Resolution(picks.iter().map(pick).collect::<Fallible<_>>()?))))
    }

    /// The release `version` of `package` in the registry, picked.
    fn pick(&(package, version): &(&str, &str)) -> Fallible<(PackageName, Picked)> {
        let version = Version::parse(version)?;
        let release = packument_of(package)?.releases.get(&version).cloned();
        let release =
            release.ok_or_else(|| format!("{package}@{version} is not in the registry"))?;
        Ok((name(package)?, Picked { version, release }))
    }

    fn request(package: &str) -> Fallible<ControlFlow<Result<Resolution, Error>, PackageName>> {
        Ok(ControlFlow::Continue(name(package)?))
    }

    /// `resolve` of the project's `requests` with the `preferred` versions and
    /// every packument of the registry known.
    fn settle(
        requests: &[(&str, &str)],
        preferred: &[(&str, &str)],
    ) -> Fallible<ControlFlow<Result<Resolution, Error>, PackageName>> {
        Ok(resolve(&requirements(requests)?, &preferences(preferred)?, &everything()?))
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
            .map(|known| Ok(resolve(&requirements, &Preferences::new(), &known?)))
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
    fn a_search_with_no_packument_needs_the_first_root() -> TestResult {
        assert_eq!(
            resolve(&requirements(&[("app", "*")])?, &Preferences::new(), &Packuments::default()),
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
            .chain([done(picks)])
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
        assert_eq!(settle(requests, preferred)?, done(picks)?);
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
        let given = Given { known: &everything()?, preferences: &Preferences::new() };
        assert_eq!(
            resolve_within(1, &requirements(&[("a", "*"), ("b", "*")])?, &given),
            ControlFlow::Break(Err(Error::Unsettled))
        );
        Ok(())
    }

    #[test]
    fn a_preferred_latest_version_spends_one_step_before_backtracking() -> TestResult {
        let given = Given { known: &everything()?, preferences: &preferences(&[("a", "2.0.0")])? };
        assert_eq!(
            resolve_within(5, &requirements(&[("a", "*"), ("b", "*")])?, &given),
            done(&[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")])?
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
        assert_eq!(settle(&[("ws", "^1")], &[])?, done(&[("ws", "1.0.0"), ("lib", "1.2.0")])?);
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
        let pinned =
            preferences(&[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0"), ("c", "2.0.0")])?;
        assert_eq!(
            tree_of(&names, &pinned, &Packuments::default()),
            ControlFlow::Continue(name("app")?)
        );
        assert_eq!(
            tree_of(&names, &pinned, &everything()?),
            ControlFlow::Break(Ok(BTreeSet::from([name("app")?, name("lib")?, name("util")?])))
        );
        Ok(())
    }

    #[test]
    fn the_tree_requests_roots_before_their_dependencies() -> TestResult {
        let roots = BTreeSet::from([name("a")?, name("z")?]);
        let pinned = preferences(&[("a", "1.0.0"), ("c", "1.0.0"), ("z", "1.0.0")])?;
        let known = Packuments::default().with(name("a")?, packument_of("a")?);
        assert_eq!(tree_of(&roots, &pinned, &known), ControlFlow::Continue(name("z")?));
        Ok(())
    }

    #[test]
    fn the_tree_follows_a_cycle_once_and_keeps_unpinned_dependencies() -> TestResult {
        let roots = BTreeSet::from([name("a")?]);
        let pinned = preferences(&[("a", "1.0.0")])?;
        let releases = packument(&[("1.0.0", &[("a", "*"), ("b", "*")])], "1.0.0")?;
        let known = Packuments::default().with(name("a")?, releases);
        assert_eq!(
            tree_of(&roots, &pinned, &known),
            ControlFlow::Break(Ok(BTreeSet::from([name("a")?, name("b")?])))
        );
        Ok(())
    }
}
