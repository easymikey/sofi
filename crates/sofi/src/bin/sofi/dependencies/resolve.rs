//! Version resolution: from root requests (`name`, npm range) to one exact
//! version per package of the whole dependency tree, as the pins to write.
//! Pure: a packument the search has not been given stops it with
//! [`Search::Need`], and the caller adds it and asks again.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::ControlFlow,
    path::PathBuf,
    rc::Rc,
};

use super::{
    config_file::Pin,
    registry::{Packument, Release},
    types::{PackageName, ParseError, Range, Version},
};
use crate::render::{Advice, Help};

/// How many versions the search tries before it gives up, so an unsatisfiable range ends.
const MAX_STEPS: u32 = 10_000;

/// An exact version per package, as `[pins]` holds them.
pub(crate) type Pins = BTreeMap<PackageName, Version>;

/// The asks the resolution starts from.
pub(crate) type Roots = Vec<(PackageName, Ask)>;

/// Who asked for a range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Requester {
    /// The project's own dependencies.
    Root,
    Package {
        name: PackageName,
        version: Version,
    },
    /// A library directory of the project, by its path as the config file
    /// writes it.
    Library {
        path: PathBuf,
    },
}

impl fmt::Display for Requester {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => write!(f, "the project"),
            Self::Package { name, version } => write!(f, "{name} {version}"),
            Self::Library { path } => write!(f, "the library at {}", path.display()),
        }
    }
}

/// A range of one package and who asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ask {
    pub(crate) range: Range,
    pub(crate) by: Requester,
}

impl fmt::Display for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} asked by {}", self.range, self.by)
    }
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub(crate) enum Error {
    /// No version satisfies every range asked for the package (one range
    /// when no version satisfies it alone).
    #[error(
        "no version of {name} satisfies {}",
        .asks.iter().map(ToString::to_string).collect::<Vec<_>>().join(" and ")
    )]
    Conflict { name: PackageName, asks: Vec<Ask> },
    /// A dependency of `by`, as written, whose name or range cannot be read.
    #[error("{by} has a dependency {dependency} that cannot be read")]
    Dependency {
        by: Requester,
        dependency: String,
        #[source]
        source: ParseError,
    },
    #[error("no set of versions agrees within the search limit")]
    Unsettled,
}

impl Advice for Error {
    fn help(&self) -> Option<Help> {
        None
    }
}

/// Where a search stands: it needs the packument of a package it has not
/// been given, or it is done.
#[derive(Debug, PartialEq)]
pub(crate) enum Search<T> {
    Need(PackageName),
    Done(Result<T, Error>),
}

/// The packuments read so far: the memo the caller keeps between searches.
#[derive(Debug, Clone, Default)]
pub(crate) struct Packuments(BTreeMap<PackageName, Rc<Packument>>);

impl Packuments {
    pub(crate) fn with(self, name: PackageName, packument: Packument) -> Self {
        Self(self.0.into_iter().chain([(name, Rc::new(packument))]).collect())
    }
}

/// A package of the tree: the version picked and that release.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Picked {
    pub(crate) version: Version,
    pub(crate) release: Rc<Release>,
}

impl Picked {
    fn pin(&self) -> Pin {
        Pin { version: self.version.clone(), integrity: self.release.integrity.clone() }
    }
}

/// The resolved tree: the version picked for each package.
#[derive(Debug, PartialEq)]
pub(crate) struct Resolution(BTreeMap<PackageName, Picked>);

impl Resolution {
    /// The pin of every package of the tree.
    pub(crate) fn pins(&self) -> BTreeMap<PackageName, Pin> {
        self.0.iter().map(|(name, picked)| (name.clone(), picked.pin())).collect()
    }

    pub(crate) fn get(&self, name: &PackageName) -> Option<&Picked> {
        self.0.get(name)
    }
}

type Entries = BTreeMap<PackageName, Picked>;

/// The ranges asked of each package so far, in the order they were made.
type Asks = BTreeMap<PackageName, Vec<Ask>>;

/// A package no version of which satisfies its asks, and how many packages
/// were chosen when that showed.
struct Conflict {
    depth: usize,
    name: PackageName,
    asks: Vec<Ask>,
}

enum Outcome {
    Solved(Entries),
    DeadEnd(Conflict),
}

/// Why a search ends before its outcome: a packument it lacks, or an error.
enum Stop {
    Need(PackageName),
    Failed(Error),
}

/// The steps left and the outcome, or why the search stopped.
type Searched = Result<(u32, Outcome), Stop>;

/// What every step of one search reads: the packuments and the pins to keep.
struct Given<'a> {
    known: &'a Packuments,
    prefer: &'a Pins,
}

/// Resolves `roots` (package name, range asked and by whom) with the
/// packuments in `known`, or names the first packument it lacks.
///
/// One version per package, found by depth-first search: the packages in name
/// order, the versions of each that satisfy every range asked for it so far,
/// the version in `prefer` first, then `latest`, then the highest. A choice
/// that leaves a package with no version is undone and the next version is
/// tried, so a preferred version moves only when nothing fits with it. A
/// conflict names the asks of the package that failed at the deepest point
/// reached.
pub(crate) fn resolve(
    roots: &[(PackageName, Ask)],
    prefer: &Pins,
    known: &Packuments,
) -> Search<Resolution> {
    resolve_within(MAX_STEPS, roots, &Given { known, prefer })
}

fn resolve_within(
    steps: u32,
    roots: &[(PackageName, Ask)],
    given: &Given<'_>,
) -> Search<Resolution> {
    match search(given, steps, &BTreeMap::new(), &with_asks(&BTreeMap::new(), roots)) {
        Ok((_, Outcome::Solved(entries))) => Search::Done(Ok(Resolution(entries))),
        Ok((_, Outcome::DeadEnd(Conflict { name, asks, .. }))) => {
            Search::Done(Err(Error::Conflict { name, asks }))
        }
        Err(Stop::Need(name)) => Search::Need(name),
        Err(Stop::Failed(error)) => Search::Done(Err(error)),
    }
}

/// `names` and every package reachable from them through the releases
/// `pins` names; a package without a pin is in the tree but leads nowhere.
pub(crate) fn tree_of(
    names: &BTreeSet<PackageName>,
    pins: &Pins,
    known: &Packuments,
) -> Search<BTreeSet<PackageName>> {
    walk(&names.iter().cloned().collect::<Vec<_>>(), BTreeSet::new(), pins, known)
}

/// `seen` and every package reachable from `todo` through `pins`.
fn walk(
    todo: &[PackageName],
    seen: BTreeSet<PackageName>,
    pins: &Pins,
    known: &Packuments,
) -> Search<BTreeSet<PackageName>> {
    match todo.split_first() {
        None => Search::Done(Ok(seen)),
        Some((name, rest)) if seen.contains(name) => walk(rest, seen, pins, known),
        Some((name, rest)) => match dependencies_of(name, pins, known) {
            Err(needed) => Search::Need(needed),
            Ok(more) => {
                let seen = seen.into_iter().chain([name.clone()]).collect();
                walk(&[rest, &more].concat(), seen, pins, known)
            }
        },
    }
}

/// What the pinned release of `name` depends on, or the packument it needs.
fn dependencies_of(
    name: &PackageName,
    pins: &Pins,
    known: &Packuments,
) -> Result<Vec<PackageName>, PackageName> {
    pins.get(name).map_or(Ok(Vec::new()), |version| {
        let packument = known.0.get(name).ok_or_else(|| name.clone())?;
        Ok(packument
            .releases
            .get(version)
            .and_then(|release| release.dependencies.as_ref().ok())
            .into_iter()
            .flat_map(BTreeMap::keys)
            .cloned()
            .collect())
    })
}

/// Chooses a version for the first package asked for and not chosen yet, then
/// for the rest; a dead end comes back as the deepest conflict met.
fn search(given: &Given<'_>, steps: u32, chosen: &Entries, asks: &Asks) -> Searched {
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
    asks: &'a Asks,
    name: &'a PackageName,
}

/// Tries the versions of `step.name` that satisfy `wanted` in turn; a dead
/// end comes back as the deepest conflict met.
fn choose(step: &Step<'_>, steps: u32, wanted: &[Ask]) -> Searched {
    let packument =
        step.given.known.0.get(step.name).ok_or_else(|| Stop::Need(step.name.clone()))?;
    let options = candidates(wanted, packument, step.given.prefer.get(step.name));
    let stuck =
        Conflict { depth: step.chosen.len(), name: step.name.clone(), asks: wanted.to_vec() };
    let tried = options
        .into_iter()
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
    asks: &[Ask],
    packument: &'a Packument,
    preferred: Option<&Version>,
) -> Vec<(&'a Version, &'a Rc<Release>)> {
    let fits = |version: &&Version| asks.iter().all(|ask| ask.range.allows(version));
    let latest_fits = |version: &&Version| {
        asks.iter().all(|ask| ask.range.as_str() == "*" || ask.range.allows(version))
    };
    let preferred = preferred.filter(fits);
    let latest =
        packument.latest.as_ref().filter(latest_fits).filter(|latest| Some(*latest) != preferred);
    let rest = packument
        .releases
        .keys()
        .rev()
        .filter(|version| {
            Some(*version) != packument.latest.as_ref() && Some(*version) != preferred
        })
        .filter(fits);
    preferred
        .into_iter()
        .chain(latest)
        .chain(rest)
        .filter_map(|version| packument.releases.get_key_value(version))
        .collect()
}

/// Chooses `option` for `name` and searches on. `Continue` is a dead end (the
/// deeper conflict of it and `best`), `Break` the end of the whole search.
fn attempt(
    step: &Step<'_>,
    steps: u32,
    best: Conflict,
    option: (&Version, &Rc<Release>),
) -> ControlFlow<Searched, (u32, Conflict)> {
    steps.checked_sub(1).map_or(ControlFlow::Break(Err(Stop::Failed(Error::Unsettled))), |left| {
        descend(step, left, best, option)
    })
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
/// the release that cannot be read fails now that the release is tried.
fn requests(name: &PackageName, picked: &Picked) -> Result<Vec<(PackageName, Ask)>, Error> {
    let by = Requester::Package { name: name.clone(), version: picked.version.clone() };
    match &picked.release.dependencies {
        Ok(dependencies) => Ok(dependencies
            .iter()
            .map(|(dependency, range)| {
                (dependency.clone(), Ask { range: range.clone(), by: by.clone() })
            })
            .collect()),
        Err(bad) => Err(Error::Dependency {
            by,
            dependency: bad.dependency.clone(),
            source: bad.source.clone(),
        }),
    }
}

/// `asks` with `more` added, each package's asks in the order they were made.
fn with_asks(asks: &Asks, more: &[(PackageName, Ask)]) -> Asks {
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
fn violation(chosen: &Entries, requests: &[(PackageName, Ask)], asks: &Asks) -> Option<Conflict> {
    requests
        .iter()
        .find(|(name, ask)| {
            chosen.get(name).is_some_and(|picked| !ask.range.allows(&picked.version))
        })
        .map(|(name, _)| Conflict {
            depth: chosen.len(),
            name: name.clone(),
            asks: asks.get(name).cloned().unwrap_or_default(),
        })
}

/// The conflict reached after more choices; `first` when they tie.
fn deeper(first: Conflict, second: Conflict) -> Conflict {
    if second.depth > first.depth { second } else { first }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            registry,
            types::{Integrity, TarballUrl},
        },
        *,
    };
    use crate::{commands::generate::report::Format, render::render};

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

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
                    .map(|&(name, range)| (name.to_owned(), range.to_owned()))
                    .map(registry::dependency)
                    .collect(),
                tarball: TarballUrl::try_from(format!("https://r/{version}.tgz").as_str())?,
                integrity: Integrity::try_from(format!("sha512-{version}"))?,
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
    ];

    fn name(text: &str) -> Fallible<PackageName> {
        Ok(PackageName::try_from(text)?)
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
    fn root(&(package, range): &(&str, &str)) -> Fallible<(PackageName, Ask)> {
        Ok((name(package)?, ask(range, Requester::Root)?))
    }

    fn roots(requests: &[(&str, &str)]) -> Fallible<Roots> {
        requests.iter().map(root).collect()
    }

    fn pins(versions: &[(&str, &str)]) -> Fallible<Pins> {
        versions
            .iter()
            .map(|&(package, version)| Ok((name(package)?, Version::parse(version)?)))
            .collect()
    }

    /// The finished search that picks each `(package, version)` of the registry.
    fn done(picks: &[(&str, &str)]) -> Fallible<Search<Resolution>> {
        Ok(Search::Done(Ok(Resolution(picks.iter().map(pick).collect::<Fallible<_>>()?))))
    }

    /// The release `version` of `package` in the registry, picked.
    fn pick(&(package, version): &(&str, &str)) -> Fallible<(PackageName, Picked)> {
        let version = Version::parse(version)?;
        let release = packument_of(package)?.releases.get(&version).cloned();
        let release =
            release.ok_or_else(|| format!("{package}@{version} is not in the registry"))?;
        Ok((name(package)?, Picked { version, release }))
    }

    fn need(package: &str) -> Fallible<Search<Resolution>> {
        Ok(Search::Need(name(package)?))
    }

    /// `resolve` of the project's `requests` with the `preferred` versions and
    /// every packument of the registry known.
    fn settle(
        requests: &[(&str, &str)],
        preferred: &[(&str, &str)],
    ) -> Fallible<Search<Resolution>> {
        Ok(resolve(&roots(requests)?, &pins(preferred)?, &everything()?))
    }

    /// What `resolve` of `requests` answers with no packument, then after
    /// each packument of `names` is added in turn.
    fn answers(requests: &[(&str, &str)], names: &[&str]) -> Fallible<Vec<Search<Resolution>>> {
        let roots = roots(requests)?;
        let first =
            |count| names.iter().take(count).try_fold(Packuments::default(), with_packument);
        (0..=names.len())
            .map(first)
            .map(|known| Ok(resolve(&roots, &Pins::new(), &known?)))
            .collect()
    }

    fn ask(range: &str, by: Requester) -> Fallible<Ask> {
        Ok(Ask { range: Range::try_from(range)?, by })
    }

    fn by(package: &str, version: &str) -> Fallible<Requester> {
        Ok(Requester::Package { name: name(package)?, version: Version::parse(version)? })
    }

    #[test]
    fn a_search_with_no_packument_needs_the_first_root() -> TestResult {
        assert_eq!(
            resolve(&roots(&[("app", "*")])?, &Pins::new(), &Packuments::default()),
            need("app")?
        );
        Ok(())
    }

    #[test]
    fn packuments_fed_in_the_order_asked_finish_the_search() -> TestResult {
        assert_eq!(
            answers(&[("app", "^1.0.0")], &["app", "lib", "util"])?,
            [
                need("app")?,
                need("lib")?,
                need("util")?,
                done(&[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")])?
            ]
        );
        Ok(())
    }

    #[test]
    fn each_packument_is_needed_once_however_often_the_search_backtracks() -> TestResult {
        assert_eq!(
            answers(&[("a", "*"), ("b", "*")], &["a", "b", "c"])?,
            [
                need("a")?,
                need("b")?,
                need("c")?,
                done(&[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")])?
            ]
        );
        Ok(())
    }

    #[test]
    fn the_highest_version_that_satisfies_the_range_is_pinned_with_its_tree() -> TestResult {
        assert_eq!(
            settle(&[("app", "~1.0.0")], &[])?,
            done(&[("app", "1.0.0"), ("lib", "1.2.0")])?
        );
        assert_eq!(
            settle(&[("app", "^1.0.0")], &[])?,
            done(&[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0")])?
        );
        Ok(())
    }

    #[test]
    fn the_latest_tag_wins_over_a_higher_version_when_it_satisfies() -> TestResult {
        assert_eq!(settle(&[("lib", ">=1")], &[])?, done(&[("lib", "1.2.0")])?);
        assert_eq!(settle(&[("lib", "^2")], &[])?, done(&[("lib", "2.0.0")])?);
        Ok(())
    }

    #[test]
    fn any_version_takes_a_prerelease_latest_tag_as_npm_does() -> TestResult {
        assert_eq!(settle(&[("next", "*")], &[])?, done(&[("next", "1.0.0-rc.3")])?);
        assert_eq!(settle(&[("next", "^0.9")], &[])?, done(&[("next", "0.9.0")])?);
        Ok(())
    }

    #[test]
    fn a_package_asked_twice_gets_one_version_that_satisfies_both() -> TestResult {
        assert_eq!(settle(&[("lib", "^1"), ("lib", "<1.2.0")], &[])?, done(&[("lib", "1.0.0")])?);
        Ok(())
    }

    #[test]
    fn a_preferred_version_that_fits_wins_over_latest() -> TestResult {
        assert_eq!(settle(&[("lib", "^1")], &[("lib", "1.0.0")])?, done(&[("lib", "1.0.0")])?);
        Ok(())
    }

    #[test]
    fn a_preferred_version_that_conflicts_moves() -> TestResult {
        assert_eq!(
            settle(&[("a", "*"), ("b", "*")], &[("a", "2.0.0")])?,
            done(&[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")])?
        );
        Ok(())
    }

    #[test]
    fn an_older_version_is_tried_when_the_latest_one_cannot_agree_with_a_sibling() -> TestResult {
        assert_eq!(
            settle(&[("a", "*"), ("b", "*")], &[])?,
            done(&[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")])?
        );
        Ok(())
    }

    #[test]
    fn a_diamond_that_needs_no_backtracking_keeps_the_latest_first_answer() -> TestResult {
        assert_eq!(
            settle(&[("a", "^2"), ("c", "*")], &[])?,
            done(&[("a", "2.0.0"), ("c", "2.0.0")])?
        );
        assert_eq!(
            settle(&[("b", "*"), ("c", "*")], &[])?,
            done(&[("b", "1.0.0"), ("c", "1.0.0")])?
        );
        Ok(())
    }

    #[test]
    fn a_conflict_that_no_choice_avoids_names_every_ask_of_the_package() -> TestResult {
        let error = Error::Conflict {
            name: name("c")?,
            asks: vec![ask("^2", by("a", "2.0.0")?)?, ask("^1", by("b", "1.0.0")?)?],
        };
        assert_eq!(
            error.to_string(),
            "no version of c satisfies ^2 asked by a 2.0.0 and ^1 asked by b 1.0.0"
        );
        assert_eq!(settle(&[("a", "^2"), ("b", "*")], &[])?, Search::Done(Err(error)));
        Ok(())
    }

    #[test]
    fn the_search_gives_up_when_its_step_budget_is_spent() -> TestResult {
        let given = Given { known: &everything()?, prefer: &Pins::new() };
        assert_eq!(
            resolve_within(1, &roots(&[("a", "*"), ("b", "*")])?, &given),
            Search::Done(Err(Error::Unsettled))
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
            asks: vec![ask("^1.1.0", Requester::Root)?, ask("^2", by("util", "1.0.0")?)?],
        };
        assert_eq!(
            error.to_string(),
            "no version of lib satisfies ^1.1.0 asked by the project and ^2 asked by util 1.0.0"
        );
        assert_eq!(settle(&[("lib", "^1.1.0"), ("util", "^1")], &[])?, Search::Done(Err(error)));
        Ok(())
    }

    #[test]
    fn a_range_nothing_satisfies_is_a_conflict_and_an_unknown_package_a_need() -> TestResult {
        let error = Error::Conflict { name: name("lib")?, asks: vec![ask("^9", Requester::Root)?] };
        assert_eq!(settle(&[("lib", "^9")], &[])?, Search::Done(Err(error)));
        assert_eq!(settle(&[("nope", "*")], &[])?, need("nope")?);
        Ok(())
    }

    #[test]
    fn a_release_with_a_range_it_cannot_read_fails_when_it_is_tried() -> TestResult {
        let error = Error::Dependency {
            by: by("odd", "1.0.0")?,
            dependency: "lib".to_owned(),
            source: ParseError::Range { text: "banana".to_owned() },
        };
        assert_eq!(
            render(&error, Format::Text),
            [
                "error: odd 1.0.0 has a dependency lib that cannot be read",
                "  cause: banana is not an npm range",
            ]
        );
        assert_eq!(settle(&[("odd", "*")], &[])?, Search::Done(Err(error)));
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
            pins(&[("app", "1.1.0"), ("lib", "1.2.0"), ("util", "2.0.0"), ("c", "2.0.0")])?;
        assert_eq!(tree_of(&names, &pinned, &Packuments::default()), Search::Need(name("app")?));
        assert_eq!(
            tree_of(&names, &pinned, &everything()?),
            Search::Done(Ok(BTreeSet::from([name("app")?, name("lib")?, name("util")?])))
        );
        Ok(())
    }
}
