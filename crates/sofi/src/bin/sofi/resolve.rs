//! Version resolution: from root requests (`name`, npm range) to one exact
//! version per package of the whole dependency tree, as the pins to write.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::Write,
    path::{Path, PathBuf},
};

use nodejs_semver::{Range, Version};

use crate::{
    npmrc::{self, Npmrc},
    registry::{self, Packument, Release},
};

/// How many times the tree is re-read before the resolution gives up settling.
const MAX_ROUNDS: u8 = 64;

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
}

impl fmt::Display for Requester {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => write!(out, "the project"),
            Self::Package { name, version } => write!(out, "{name}@{version}"),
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
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{} (asked by {})", self.range, self.by)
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
    Range {
        name: String,
        ask: Box<Ask>,
        message: String,
    },
    #[error("the dependency tree does not settle on one version per package")]
    Unsettled,
}

impl Error {
    /// The line to add to `.npmrc` that fixes the error, if one would.
    pub(crate) fn help(&self) -> Option<String> {
        match self {
            Self::Registry(error) => error.help(),
            Self::Npmrc(_)
            | Self::Conflict { .. }
            | Self::Range { .. }
            | Self::Unsettled => None,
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

/// A package of the tree: its packument, the version picked, that release.
#[derive(Debug, Clone)]
struct Entry {
    packument: Packument,
    version: Version,
    release: Release,
}

type Entries = BTreeMap<String, Entry>;

/// Resolves `roots` (package name, npm range) through `source`, which answers
/// with the packument of a package.
///
/// One version per package: the `latest` dist-tag when it satisfies every
/// range asked for the package, else the highest version that does. The tree
/// is read again from the versions picked until they stop changing.
// shortcut: no backtracking; a version picked on a partial view that is later
// replaced can still raise a conflict, upgrade when a real tree does.
pub(crate) fn resolve(
    roots: &[(String, String)],
    source: &impl Fn(&str) -> Result<Packument, registry::Error>,
) -> Result<Resolution, Error> {
    settle(roots, source, &BTreeMap::new(), MAX_ROUNDS).map(|entries| Resolution {
        pins: entries
            .iter()
            .map(|(name, entry)| (name.clone(), entry.version.clone()))
            .collect(),
        sources: entries
            .into_iter()
            .map(|(name, entry)| {
                (
                    name,
                    Source {
                        tarball: entry.release.tarball,
                        integrity: entry.release.integrity,
                    },
                )
            })
            .collect(),
    })
}

fn versions(entries: &Entries) -> BTreeMap<&str, &Version> {
    entries
        .iter()
        .map(|(name, entry)| (name.as_str(), &entry.version))
        .collect()
}

/// Steps from `entries` until a step changes no version.
fn settle(
    roots: &[(String, String)],
    source: &impl Fn(&str) -> Result<Packument, registry::Error>,
    entries: &Entries,
    rounds: u8,
) -> Result<Entries, Error> {
    let next = step(roots, source, entries)?;
    if versions(&next) == versions(entries) {
        Ok(next)
    } else {
        rounds.checked_sub(1).map_or(Err(Error::Unsettled), |left| {
            settle(roots, source, &next, left)
        })
    }
}

/// Picks a version for every package the roots reach through `known`.
fn step(
    roots: &[(String, String)],
    source: &impl Fn(&str) -> Result<Packument, registry::Error>,
    known: &Entries,
) -> Result<Entries, Error> {
    let root_asks = roots
        .iter()
        .map(|(name, range)| {
            (
                name.clone(),
                Ask {
                    range: range.clone(),
                    by: Requester::Root,
                },
            )
        })
        .collect();
    group(&gather(known, root_asks, &BTreeSet::new()))
        .into_iter()
        .map(|(name, asks)| {
            let packument = known
                .get(&name)
                .map_or_else(|| source(&name), |entry| Ok(entry.packument.clone()))?;
            let (version, release) = pick(&name, &asks, &packument)?;
            Ok((
                name,
                Entry {
                    packument,
                    version,
                    release,
                },
            ))
        })
        .collect()
}

/// `asks` plus what every package of `known` they reach asks in turn;
/// `expanded` are the packages already counted.
fn gather(
    known: &Entries,
    asks: Vec<(String, Ask)>,
    expanded: &BTreeSet<String>,
) -> Vec<(String, Ask)> {
    let fresh: BTreeSet<String> = asks
        .iter()
        .map(|(name, _)| name)
        .filter(|name| known.contains_key(*name) && !expanded.contains(*name))
        .cloned()
        .collect();
    if fresh.is_empty() {
        return asks;
    }
    let more: Vec<(String, Ask)> = fresh
        .iter()
        .filter_map(|name| known.get(name).map(|entry| (name, entry)))
        .flat_map(|(name, entry)| {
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
                                name: name.clone(),
                                version: entry.version.clone(),
                            },
                        },
                    )
                })
        })
        .collect();
    gather(
        known,
        asks.into_iter().chain(more).collect(),
        &expanded.iter().cloned().chain(fresh).collect(),
    )
}

/// The asks of every package, in the order they were made.
fn group(asks: &[(String, Ask)]) -> BTreeMap<String, Vec<Ask>> {
    asks.iter()
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|name| {
            (
                name.clone(),
                asks.iter()
                    .filter(|(asked, _)| asked == name)
                    .map(|(_, ask)| ask.clone())
                    .collect(),
            )
        })
        .collect()
}

/// The version of `packument` that satisfies every ask: `latest`, else the
/// highest.
fn pick(
    name: &str,
    asks: &[Ask],
    packument: &Packument,
) -> Result<(Version, Release), Error> {
    let ranges = asks
        .iter()
        .map(|ask| {
            Range::parse(&ask.range).map_err(|error| Error::Range {
                name: name.to_owned(),
                ask: Box::new(ask.clone()),
                message: error.to_string(),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let fits = |version: &&Version| ranges.iter().all(|range| version.satisfies(range));
    packument
        .latest
        .iter()
        .find(fits)
        .or_else(|| packument.releases.keys().rev().find(fits))
        .and_then(|version| packument.releases.get_key_value(version))
        .map(|(version, release)| (version.clone(), release.clone()))
        .ok_or_else(|| Error::Conflict {
            name: name.to_owned(),
            asks: asks.to_vec(),
        })
}

/// A hidden command to try the engine: `sofi debug-resolve lit@^3`, with the
/// registries and tokens of the `.npmrc` files.
#[derive(Debug, clap::Args)]
pub(crate) struct DebugResolve {
    /// `name@range` (`@scope/name@range` for a scoped package); no range is
    /// `*`.
    #[arg(required = true, value_parser = parse_spec)]
    specs: Vec<(String, String)>,
    /// The directory whose `.npmrc` comes after the project's; for tests.
    /// Default: `$HOME`.
    #[arg(long, value_name = "DIR")]
    home: Option<PathBuf>,
}

fn parse_spec(text: &str) -> Result<(String, String), String> {
    let (name, range) = text
        .rsplit_once('@')
        .filter(|(name, _)| !name.is_empty())
        .unwrap_or((text, "*"));
    if name.is_empty() {
        Err(format!("{text}: no package name"))
    } else {
        Ok((name.to_owned(), range.to_owned()))
    }
}

/// Runs `sofi debug-resolve`: a line `name@version tarball integrity` per
/// package of the tree.
pub(crate) fn debug_resolve(
    args: &DebugResolve,
    out: &mut impl Write,
) -> Result<(), Error> {
    let home = args
        .home
        .clone()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from));
    let npmrc = Npmrc::load(Path::new("."), home.as_deref(), &|name| {
        std::env::var(name).ok()
    })?;
    let resolution = resolve(&args.specs, &|name| npmrc.packument(name))?;
    resolution
        .pins
        .iter()
        .filter_map(|(name, version)| {
            resolution
                .sources
                .get(name)
                .map(|source| (name, version, source))
        })
        .for_each(|(name, version, source)| {
            // A closed stream only loses the notes, not the run.
            drop(writeln!(
                out,
                "{name}@{version} {} {}",
                source.tarball, source.integrity
            ));
        });
    Ok(())
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]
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
                .map(|(version, dependencies)| {
                    Ok((
                        Version::parse(version)?,
                        Release {
                            dependencies: dependencies
                                .iter()
                                .map(|(name, range)| {
                                    ((*name).to_owned(), (*range).to_owned())
                                })
                                .collect(),
                            tarball: format!("https://r/{version}.tgz"),
                            integrity: format!("sha512-{version}"),
                        },
                    ))
                })
                .collect::<Result<_, Box<dyn std::error::Error>>>()?,
            latest: Some(Version::parse(latest)?),
        })
    }

    /// The registry of the tests: three packages.
    fn source(name: &str) -> Result<Packument, registry::Error> {
        let known = match name {
            "app" => packument(
                &[
                    ("1.0.0", &[("lib", "^1.0.0")]),
                    ("1.1.0", &[("lib", "^1.1.0"), ("util", "^2")]),
                ],
                "1.1.0",
            ),
            "lib" => {
                packument(&[("1.0.0", &[]), ("1.2.0", &[]), ("2.0.0", &[])], "1.2.0")
            }
            "util" => {
                packument(&[("1.0.0", &[("lib", "^2")]), ("2.0.0", &[])], "2.0.0")
            }
            _ => return Err(not_found(name)),
        };
        known.map_err(|error| registry::Error::Malformed {
            name: name.to_owned(),
            message: error.to_string(),
        })
    }

    fn not_found(name: &str) -> registry::Error {
        registry::Error::NotFound {
            host: "test".to_owned(),
            name: name.to_owned(),
            scope: None,
        }
    }

    fn roots(requests: &[(&str, &str)]) -> Vec<(String, String)> {
        requests
            .iter()
            .map(|(name, range)| ((*name).to_owned(), (*range).to_owned()))
            .collect()
    }

    fn pins_of(requests: &[(&str, &str)]) -> Result<Vec<String>, Error> {
        resolve(&roots(requests), &source).map(|resolution| {
            resolution
                .pins
                .iter()
                .map(|(name, version)| format!("{name}@{version}"))
                .collect()
        })
    }

    #[test]
    fn the_highest_version_that_satisfies_the_range_is_pinned_with_its_tree()
    -> TestResult {
        assert_eq!(pins_of(&[("app", "~1.0.0")])?, ["app@1.0.0", "lib@1.2.0"]);
        assert_eq!(
            pins_of(&[("app", "^1.0.0")])?,
            ["app@1.1.0", "lib@1.2.0", "util@2.0.0"]
        );
        Ok(())
    }

    #[test]
    fn the_latest_tag_wins_over_a_higher_version_when_it_satisfies() -> TestResult {
        assert_eq!(pins_of(&[("lib", ">=1")])?, ["lib@1.2.0"]);
        assert_eq!(pins_of(&[("lib", "^2")])?, ["lib@2.0.0"]);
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
        assert!(failure(&[("lib", "banana")]).is_some_and(|error| {
            error.starts_with("lib: cannot read the range banana")
        }));
    }

    #[test]
    fn a_spec_splits_at_the_last_at_sign_but_not_a_scope() {
        assert_eq!(parse_spec("lit@^3"), Ok(("lit".into(), "^3".into())));
        assert_eq!(
            parse_spec("@acme/ui-kit@~1.0.0"),
            Ok(("@acme/ui-kit".into(), "~1.0.0".into()))
        );
        assert_eq!(
            parse_spec("@acme/icons"),
            Ok(("@acme/icons".into(), "*".into()))
        );
        assert_eq!(parse_spec("lit"), Ok(("lit".into(), "*".into())));
    }
}
