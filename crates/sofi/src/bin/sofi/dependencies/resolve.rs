//! Version resolution: from root requests (`name`, npm range) to one exact
//! version per package of the whole dependency tree, as the pins to write.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::ControlFlow,
    rc::Rc,
};

use nodejs_semver::{Range, Version};

use super::{
    npmrc,
    registry::{self, Packument, Release},
};

/// How many versions the search tries before it gives up.
const MAX_STEPS: u32 = 10_000;

/// The exact version of every package of the resolved tree.
pub(crate) type Pins = BTreeMap<String, Version>;

/// Who asked for a range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Requester {
    /// The project's own dependencies.
    Root,
    Package {
        name: String,
        version: Version,
    },
    /// A library directory of the project, as `name@version (path dir)`.
    Library(String),
}

impl fmt::Display for Requester {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => write!(f, "the project"),
            Self::Package { name, version } => write!(f, "{name}@{version}"),
            Self::Library(label) => write!(f, "{label}"),
        }
    }
}

/// A range of one package and who asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ask {
    pub(crate) range: String,
    pub(crate) by: Requester,
}

impl fmt::Display for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (asked by {})", self.range, self.by)
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error(transparent)]
    Registry(#[from] registry::Error),
    #[error(transparent)]
    Npmrc(#[from] npmrc::Error),
    /// No version satisfies every range asked for the package (one range
    /// when no version satisfies it alone).
    #[error(
        "no version of {name} satisfies {}",
        .asks.iter().map(ToString::to_string).collect::<Vec<_>>().join(" and ")
    )]
    Conflict { name: String, asks: Vec<Ask> },
    #[error("{name}: cannot read the range {ask}: {message}")]
    Range { name: String, ask: Box<Ask>, message: String },
    #[error("no set of versions that agree was found within the search limit")]
    Unsettled,
}

impl Error {
    /// The line to add to `.npmrc` that fixes the error, if one would.
    pub(crate) fn help(&self) -> Option<String> {
        match self {
            Self::Registry(error) => error.help(),
            Self::Npmrc(_) | Self::Conflict { .. } | Self::Range { .. } | Self::Unsettled => None,
        }
    }
}

/// Where to download one pinned package and how to verify it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) tarball: String,
    pub(crate) integrity: String,
}

/// The resolved tree: `pins` and, under the same names, where to get each.
#[derive(Debug)]
pub(crate) struct Resolution {
    pub(crate) pins: Pins,
    pub(crate) sources: BTreeMap<String, Source>,
}

/// A package of the tree: the version picked and that release.
#[derive(Debug, Clone)]
struct Entry {
    version: Version,
    release: Rc<Release>,
}

type Entries = BTreeMap<String, Entry>;

/// The ranges asked of each package so far, in the order they were made.
type Asks = BTreeMap<String, Vec<Ask>>;

/// A package no version of which satisfies its asks, and how many packages
/// were chosen when that showed.
struct Conflict {
    depth: usize,
    name: String,
    asks: Vec<Ask>,
}

enum Outcome {
    Solved(Entries),
    DeadEnd(Conflict),
}

/// What the search keeps across the choices it undoes: the packuments read
/// and the versions it may still try.
struct Memo {
    packuments: BTreeMap<String, Rc<Packument>>,
    steps: u32,
}

type Searched = Result<(Memo, Outcome), Error>;

/// Resolves `roots` (package name, range asked and by whom) through `source`,
/// which answers with the packument of a package.
///
/// One version per package, found by depth-first search: the packages in name
/// order, the versions of each that satisfy every range asked for it so far,
/// `latest` first and then the highest. A choice that leaves a package with no
/// version is undone and the next version is tried. A conflict names the asks
/// of the package that failed at the deepest point reached.
pub(crate) fn resolve(
    roots: &[(String, Ask)],
    source: &impl Fn(&str) -> Result<Packument, registry::Error>,
) -> Result<Resolution, Error> {
    resolve_within(MAX_STEPS, roots, source)
}

fn resolve_within(
    steps: u32,
    roots: &[(String, Ask)],
    source: &impl Fn(&str) -> Result<Packument, registry::Error>,
) -> Result<Resolution, Error> {
    let memo = Memo { packuments: BTreeMap::new(), steps };
    search(source, memo, &BTreeMap::new(), &with_asks(&BTreeMap::new(), roots)).and_then(
        |(_, outcome)| match outcome {
            Outcome::Solved(entries) => Ok(resolution(entries)),
            Outcome::DeadEnd(Conflict { name, asks, .. }) => Err(Error::Conflict { name, asks }),
        },
    )
}

fn resolution(entries: Entries) -> Resolution {
    Resolution {
        pins: entries.iter().map(|(name, entry)| (name.clone(), entry.version.clone())).collect(),
        sources: entries
            .into_iter()
            .map(|(name, entry)| {
                (
                    name,
                    Source {
                        tarball: entry.release.tarball.clone(),
                        integrity: entry.release.integrity.clone(),
                    },
                )
            })
            .collect(),
    }
}

/// Chooses a version for the first package asked for and not chosen yet, then
/// for the rest; a dead end comes back as the deepest conflict met.
fn search(
    source: &impl Fn(&str) -> Result<Packument, registry::Error>,
    memo: Memo,
    chosen: &Entries,
    asks: &Asks,
) -> Searched {
    match asks.iter().find(|(name, _)| !chosen.contains_key(*name)) {
        None => Ok((memo, Outcome::Solved(chosen.clone()))),
        Some((name, wanted)) => choose(&Step { source, chosen, asks, name }, memo, wanted),
    }
}

/// Where the search stands when it picks a version for `name`: the packument
/// `source`, the versions `chosen` so far and every ask made so far.
struct Step<'a, S> {
    source: &'a S,
    chosen: &'a Entries,
    asks: &'a Asks,
    name: &'a str,
}

/// Tries the versions of `step.name` that satisfy `wanted` in turn; a dead
/// end comes back as the deepest conflict met.
fn choose<S: Fn(&str) -> Result<Packument, registry::Error>>(
    step: &Step<'_, S>,
    memo: Memo,
    wanted: &[Ask],
) -> Searched {
    let (memo, packument) = load(step.source, memo, step.name)?;
    let options = candidates(step.name, wanted, &packument)?;
    let stuck =
        Conflict { depth: step.chosen.len(), name: step.name.to_owned(), asks: wanted.to_vec() };
    let tried = options
        .into_iter()
        .try_fold((memo, stuck), |(kept, best), option| attempt(step, kept, best, option));
    match tried {
        ControlFlow::Break(done) => done,
        ControlFlow::Continue((kept, best)) => Ok((kept, Outcome::DeadEnd(best))),
    }
}

/// The packument of `name`, from the memo or else from `source` (once).
fn load(
    source: &impl Fn(&str) -> Result<Packument, registry::Error>,
    memo: Memo,
    name: &str,
) -> Result<(Memo, Rc<Packument>), Error> {
    if let Some(packument) = memo.packuments.get(name).cloned() {
        Ok((memo, packument))
    } else {
        let packument = Rc::new(source(name)?);
        let steps = memo.steps;
        let packuments =
            memo.packuments.into_iter().chain([(name.to_owned(), Rc::clone(&packument))]).collect();
        Ok((Memo { packuments, steps }, packument))
    }
}

/// The versions of `packument` that satisfy every ask: `latest`, then the rest
/// from the highest down. An ask of `*` takes `latest` even when it is a
/// prerelease, which `*` leaves out, as npm does.
fn candidates<'a>(
    name: &str,
    asks: &[Ask],
    packument: &'a Packument,
) -> Result<Vec<(&'a Version, &'a Release)>, Error> {
    let ranges = asks.iter().map(|ask| parse_range(name, ask)).collect::<Result<Vec<_>, _>>()?;
    let fits = |version: &&Version| ranges.iter().all(|range| version.satisfies(range));
    let latest_fits = |version: &&Version| {
        ranges.iter().zip(asks).all(|(range, ask)| ask.range == "*" || version.satisfies(range))
    };
    Ok(packument
        .latest
        .iter()
        .filter(latest_fits)
        .chain(
            packument
                .releases
                .keys()
                .rev()
                .filter(|version| Some(*version) != packument.latest.as_ref())
                .filter(fits),
        )
        .filter_map(|version| packument.releases.get_key_value(version))
        .collect())
}

fn parse_range(name: &str, ask: &Ask) -> Result<Range, Error> {
    Range::parse(&ask.range).map_err(|error| Error::Range {
        name: name.to_owned(),
        ask: Box::new(ask.clone()),
        message: error.to_string(),
    })
}

/// Chooses `option` for `name` and searches on. `Continue` is a dead end (the
/// deeper conflict of it and `best`), `Break` the end of the whole search.
fn attempt<S: Fn(&str) -> Result<Packument, registry::Error>>(
    step: &Step<'_, S>,
    memo: Memo,
    best: Conflict,
    option: (&Version, &Release),
) -> ControlFlow<Searched, (Memo, Conflict)> {
    memo.steps.checked_sub(1).map_or(ControlFlow::Break(Err(Error::Unsettled)), |steps| {
        descend(step, Memo { steps, ..memo }, best, option)
    })
}

fn descend<S: Fn(&str) -> Result<Packument, registry::Error>>(
    step: &Step<'_, S>,
    memo: Memo,
    best: Conflict,
    (version, release): (&Version, &Release),
) -> ControlFlow<Searched, (Memo, Conflict)> {
    let entry = Entry { version: version.clone(), release: Rc::new(release.clone()) };
    let requests = requests(step.name, &entry);
    let chosen: Entries = step
        .chosen
        .iter()
        .map(|(other, kept)| (other.clone(), kept.clone()))
        .chain([(step.name.to_owned(), entry)])
        .collect();
    let asks = with_asks(step.asks, &requests);
    match violation(&chosen, &requests, &asks) {
        Err(error) => ControlFlow::Break(Err(error)),
        Ok(Some(conflict)) => ControlFlow::Continue((memo, deeper(best, conflict))),
        Ok(None) => match search(step.source, memo, &chosen, &asks) {
            Ok((memo, Outcome::DeadEnd(conflict))) => {
                ControlFlow::Continue((memo, deeper(best, conflict)))
            }
            done => ControlFlow::Break(done),
        },
    }
}

/// What `entry`, the choice for `name`, asks of its dependencies.
fn requests(name: &str, entry: &Entry) -> Vec<(String, Ask)> {
    entry
        .release
        .dependencies
        .iter()
        .map(|(dependency, range)| {
            (
                dependency.clone(),
                Ask {
                    range: range.clone(),
                    by: Requester::Package {
                        name: name.to_owned(),
                        version: entry.version.clone(),
                    },
                },
            )
        })
        .collect()
}

/// `asks` with `more` added, each package's asks in the order they were made.
fn with_asks(asks: &Asks, more: &[(String, Ask)]) -> Asks {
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
    requests: &[(String, Ask)],
    asks: &Asks,
) -> Result<Option<Conflict>, Error> {
    requests
        .iter()
        .filter_map(|(name, ask)| chosen.get(name).map(|entry| (name, ask, entry)))
        .map(|(name, ask, entry)| {
            parse_range(name, ask).map(|range| (!entry.version.satisfies(&range)).then_some(name))
        })
        .find_map(Result::transpose)
        .transpose()
        .map(|failed| {
            failed.map(|name| Conflict {
                depth: chosen.len(),
                name: name.clone(),
                asks: asks.get(name).cloned().unwrap_or_default(),
            })
        })
}

/// The conflict reached after more choices; `first` when they tie.
fn deeper(first: Conflict, second: Conflict) -> Conflict {
    if second.depth > first.depth { second } else { first }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A packument of `releases` (version, dependencies) whose `latest` tag is
    /// `latest`.
    fn packument(
        releases: &[(&str, &[(&str, &str)])],
        latest: &str,
    ) -> Result<Packument, Box<dyn std::error::Error>> {
        Ok(Packument {
            releases: releases
                .iter()
                .map(|(version, dependencies)| release(version, dependencies))
                .collect::<Result<_, Box<dyn std::error::Error>>>()?,
            latest: Some(Version::parse(latest)?),
        })
    }

    /// The release `version` of a test package with `dependencies`.
    fn release(
        version: &str,
        dependencies: &[(&str, &str)],
    ) -> Result<(Version, Release), Box<dyn std::error::Error>> {
        Ok((
            Version::parse(version)?,
            Release {
                dependencies: dependencies
                    .iter()
                    .map(|(name, range)| ((*name).to_owned(), (*range).to_owned()))
                    .collect(),
                tarball: format!("https://r/{version}.tgz"),
                integrity: format!("sha512-{version}"),
            },
        ))
    }

    /// The releases of a test package: version, dependencies.
    type Releases = &'static [(&'static str, &'static [(&'static str, &'static str)])];

    /// The registry of the tests: three packages (name, releases, latest).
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
    ];

    fn source(name: &str) -> Result<Packument, registry::Error> {
        let (_, releases, latest) =
            REGISTRY.iter().find(|(known, ..)| *known == name).ok_or_else(|| not_found(name))?;
        packument(releases, latest).map_err(|error| registry::Error::Malformed {
            name: name.to_owned(),
            message: error.to_string(),
        })
    }

    fn not_found(name: &str) -> registry::Error {
        registry::Error::NotFound { host: "test".to_owned(), name: name.to_owned(), scope: None }
    }

    fn roots(requests: &[(&str, &str)]) -> Vec<(String, Ask)> {
        requests.iter().map(root_ask).collect()
    }

    /// The project's ask for `range` of `name`.
    fn root_ask((name, range): &(&str, &str)) -> (String, Ask) {
        ((*name).to_owned(), Ask { range: (*range).to_owned(), by: Requester::Root })
    }

    fn pins_of(requests: &[(&str, &str)]) -> Result<Vec<String>, Error> {
        let resolution = resolve(&roots(requests), &source)?;
        Ok(resolution.pins.iter().map(|(name, version)| format!("{name}@{version}")).collect())
    }

    #[test]
    fn the_highest_version_that_satisfies_the_range_is_pinned_with_its_tree() -> TestResult {
        assert_eq!(pins_of(&[("app", "~1.0.0")])?, ["app@1.0.0", "lib@1.2.0"]);
        assert_eq!(pins_of(&[("app", "^1.0.0")])?, ["app@1.1.0", "lib@1.2.0", "util@2.0.0"]);
        Ok(())
    }

    #[test]
    fn the_latest_tag_wins_over_a_higher_version_when_it_satisfies() -> TestResult {
        assert_eq!(pins_of(&[("lib", ">=1")])?, ["lib@1.2.0"]);
        assert_eq!(pins_of(&[("lib", "^2")])?, ["lib@2.0.0"]);
        Ok(())
    }

    #[test]
    fn any_version_takes_a_prerelease_latest_tag_as_npm_does() -> TestResult {
        assert_eq!(pins_of(&[("next", "*")])?, ["next@1.0.0-rc.3"]);
        assert_eq!(pins_of(&[("next", "^0.9")])?, ["next@0.9.0"]);
        Ok(())
    }

    #[test]
    fn a_package_asked_twice_gets_one_version_that_satisfies_both() -> TestResult {
        assert_eq!(pins_of(&[("lib", "^1"), ("lib", "<1.2.0")])?, ["lib@1.0.0"]);
        Ok(())
    }

    fn failure(requests: &[(&str, &str)]) -> Option<String> {
        pins_of(requests).err().map(|error| error.to_string())
    }

    fn settled(requests: &[(&str, &str)]) -> Result<Vec<String>, String> {
        pins_of(requests).map_err(|error| error.to_string())
    }

    #[test]
    fn an_older_version_is_tried_when_the_latest_one_cannot_agree_with_a_sibling() {
        assert_eq!(
            settled(&[("a", "*"), ("b", "*")]),
            Ok(vec!["a@1.0.0".to_owned(), "b@1.0.0".to_owned(), "c@1.0.0".to_owned()])
        );
    }

    #[test]
    fn a_diamond_that_needs_no_backtracking_keeps_the_latest_first_answer() {
        assert_eq!(
            settled(&[("a", "^2"), ("c", "*")]),
            Ok(vec!["a@2.0.0".to_owned(), "c@2.0.0".to_owned()])
        );
        assert_eq!(
            settled(&[("b", "*"), ("c", "*")]),
            Ok(vec!["b@1.0.0".to_owned(), "c@1.0.0".to_owned()])
        );
    }

    #[test]
    fn a_conflict_that_no_choice_avoids_names_every_ask_of_the_package() {
        assert_eq!(
            failure(&[("a", "^2"), ("b", "*")]).as_deref(),
            Some("no version of c satisfies ^2 (asked by a@2.0.0) and ^1 (asked by b@1.0.0)")
        );
    }

    #[test]
    fn the_search_gives_up_when_its_step_budget_is_spent() {
        assert_eq!(
            resolve_within(1, &roots(&[("a", "*"), ("b", "*")]), &source)
                .err()
                .map(|error| error.to_string())
                .as_deref(),
            Some("no set of versions that agree was found within the search limit")
        );
    }

    #[test]
    fn the_same_input_gives_the_same_pins() {
        assert_eq!(settled(&[("a", "*"), ("b", "*")]), settled(&[("a", "*"), ("b", "*")]));
    }

    /// `source`, counting each call in `calls`.
    fn counted_source(
        calls: &std::sync::atomic::AtomicUsize,
        name: &str,
    ) -> Result<Packument, registry::Error> {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        source(name)
    }

    #[test]
    fn a_packument_is_fetched_once_however_often_the_search_backtracks() -> TestResult {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        resolve(&roots(&[("a", "*"), ("b", "*")]), &|name| counted_source(&calls, name))?;
        assert_eq!(calls.into_inner(), 3);
        Ok(())
    }

    #[test]
    fn a_conflict_names_the_package_and_who_asked_for_each_range() {
        assert_eq!(
            failure(&[("lib", "^1.1.0"), ("util", "^1")]).as_deref(),
            Some(
                "no version of lib satisfies ^1.1.0 (asked by the project) and ^2 (asked by util@1.0.0)"
            )
        );
    }

    #[test]
    fn a_range_nothing_satisfies_and_an_unknown_package_are_errors() {
        assert_eq!(
            failure(&[("lib", "^9")]).as_deref(),
            Some("no version of lib satisfies ^9 (asked by the project)")
        );
        assert_eq!(
            failure(&[("nope", "*")]).as_deref(),
            Some("package nope was not found on test")
        );
        assert!(
            failure(&[("lib", "banana")])
                .is_some_and(|error| error.starts_with("lib: cannot read the range banana"))
        );
    }
}
