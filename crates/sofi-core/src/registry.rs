//! The packument of a package, as the resolver reads it: what a registry
//! knows about one package, already parsed.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
use core::str::FromStr;

use crate::package::{Integrity, PackageName, ParseError, Range, RegistryUrl, TarballUrl, Version};

pub mod advisory;

/// Why what a registry sent is not a packument.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The text is not the JSON of a packument.
    #[error("the answer of {} about {name} is not a packument", registry.as_str())]
    Packument {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
        /// What the JSON reader says.
        #[source]
        source: serde_json::Error,
    },
}

/// What a registry knows about one package.
///
/// # Examples
///
/// ```
/// # use sofi_core::registry::Packument;
/// let packument = Packument { releases: Default::default(), latest: None };
/// assert!(packument.releases.is_empty());
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Packument {
    /// Every usable release, by version.
    pub releases: BTreeMap<Version, Rc<Release>>,
    /// The `latest` dist-tag, when it names a release.
    pub latest: Option<Version>,
}

/// One version of a package.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package::{Integrity, TarballUrl}, registry::Release};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let release = Release {
///     dependencies: Ok(Default::default()),
///     tarball: TarballUrl::try_from("https://r/x.tgz")?,
///     integrity: Integrity::try_from("sha512-x")?,
/// };
/// assert!(release.dependencies.is_ok());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// Package name to npm range: `dependencies` and `peerDependencies`
    /// without the optional ones. Err keeps today's behaviour: a bad range
    /// fails only when the resolver tries this release.
    pub dependencies: Result<BTreeMap<PackageName, Range>, BadDependency>,
    /// Where the tarball is served.
    pub tarball: TarballUrl,
    /// The digest the tarball must have.
    pub integrity: Integrity,
}

/// A dependency of a release whose name or range cannot be read: its name as
/// written, and which of the two is wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct BadDependency {
    /// The dependency's name as written.
    pub dependency: String,
    /// Which of its name and range is wrong.
    pub source: ParseError,
}

/// A raw dependency entry, read; [`BadDependency`] when the name or the range
/// does not parse.
pub(crate) fn dependency(
    (name, range): (String, String),
) -> Result<(PackageName, Range), BadDependency> {
    PackageName::try_from(name.as_str())
        .and_then(|package| Range::try_from(range.as_str()).map(|parsed| (package, parsed)))
        .map_err(|source| BadDependency { dependency: name, source })
}

/// What a registry sends of one package, as far as the resolver reads it.
#[derive(Debug, serde::Deserialize)]
struct Raw {
    #[serde(default)]
    versions: BTreeMap<String, RawRelease>,
    #[serde(default, rename = "dist-tags")]
    dist_tags: BTreeMap<String, String>,
}

/// One entry of `versions`.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawRelease {
    dependencies: BTreeMap<String, String>,
    peer_dependencies: BTreeMap<String, String>,
    optional_dependencies: BTreeMap<String, String>,
    peer_dependencies_meta: BTreeMap<String, RawPeerMeta>,
    dist: RawDist,
}

/// One entry of `peerDependenciesMeta`.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct RawPeerMeta {
    optional: bool,
}

/// The `dist` of a release.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct RawDist {
    tarball: Option<String>,
    integrity: Option<String>,
}

impl RawRelease {
    /// The release, unless it has no usable tarball URL or no sha512 digest to
    /// verify it with.
    // shortcut: a release with only a legacy `shasum` is skipped; upgrade when
    // a library depends on one.
    fn into_release(self) -> Option<Release> {
        let skipped: BTreeSet<String> = self
            .optional_dependencies
            .into_keys()
            .chain(
                self.peer_dependencies_meta
                    .into_iter()
                    .filter(|(_, meta)| meta.optional)
                    .map(|(name, _)| name),
            )
            .collect();
        Some(Release {
            dependencies: self
                .peer_dependencies
                .into_iter()
                .chain(self.dependencies)
                .filter(|(name, _)| !skipped.contains(name))
                .map(dependency)
                .collect(),
            tarball: self.dist.tarball.and_then(|url| TarballUrl::try_from(url.as_str()).ok())?,
            integrity: self.dist.integrity.and_then(|text| Integrity::try_from(text).ok())?,
        })
    }
}

/// A `versions` entry as a release, unless its version or release is unusable.
fn versioned((version, release): (String, RawRelease)) -> Option<(Version, Rc<Release>)> {
    Version::parse(version).ok().zip(release.into_release().map(Rc::new))
}

impl Raw {
    fn into_packument(self) -> Packument {
        let releases: BTreeMap<Version, Rc<Release>> =
            self.versions.into_iter().filter_map(versioned).collect();
        let latest = self
            .dist_tags
            .get("latest")
            .and_then(|version| Version::parse(version).ok())
            .filter(|version| releases.contains_key(version));
        Packument { releases, latest }
    }
}

/// The packument in the JSON of a registry's answer; a release that has no
/// usable version, tarball or digest is left out.
impl FromStr for Packument {
    type Err = serde_json::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        serde_json::from_str::<Raw>(text).map(Raw::into_packument)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_without_a_digest_is_left_out_and_latest_must_be_kept()
    -> Result<(), serde_json::Error> {
        let text = r#"{"versions":{
            "1.0.0":{"dist":{"tarball":"https://r/a.tgz","integrity":"sha512-x"}},
            "2.0.0":{"dist":{"tarball":"https://r/b.tgz"}}},
            "dist-tags":{"latest":"2.0.0"}}"#;
        let packument: Packument = text.parse()?;
        assert_eq!(packument.releases.len(), 1);
        assert_eq!(packument.latest, None);
        Ok(())
    }

    #[test]
    fn text_that_is_not_json_is_refused() {
        assert_eq!("not json".parse::<Packument>().err().map(|_| ()), Some(()));
    }

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    #[test]
    fn a_packument_keeps_runtime_and_peer_dependencies_but_not_optional_ones() -> TestResult {
        let packument: Packument = r#"{"dist-tags": {"latest": "1.0.0"}, "versions": {
              "1.0.0": {
                "dependencies": {"a": "^1", "fsevents": "^2"},
                "optionalDependencies": {"fsevents": "^2"},
                "peerDependencies": {"b": "^2", "c": "^3"},
                "peerDependenciesMeta": {"c": {"optional": true}},
                "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-x"}
              },
              "1.1.0": {"dist": {"tarball": "https://r/y.tgz"}},
              "1.2.0": {"dist": {"tarball": "https://r/z.tgz", "integrity": "sha1-z"}},
              "1.3.0": {"dist": {"tarball": "http://r/w.tgz", "integrity": "sha512-w"}},
              "not-a-version": {"dist": {"tarball": "t", "integrity": "i"}}
            }}"#
        .parse()?;
        let release =
            packument.releases.get(&Version::parse("1.0.0")?).ok_or("1.0.0 is missing")?;
        assert_eq!(
            release
                .dependencies
                .as_ref()
                .map(|names| names.keys().map(PackageName::as_str).collect()),
            Ok(alloc::vec!["a", "b"])
        );
        assert_eq!(packument.releases.len(), 1);
        assert_eq!(packument.latest, Some(Version::parse("1.0.0")?));
        Ok(())
    }

    #[test]
    fn a_bad_dependency_range_waits_in_its_release() -> TestResult {
        let packument: Packument = r#"{"versions": {"1.0.0": {
                "dependencies": {"a": "^1", "b": "banana"},
                "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-x"}
            }}}"#
            .parse()?;
        let bad = packument
            .releases
            .get(&Version::parse("1.0.0")?)
            .and_then(|release| release.dependencies.clone().err())
            .map(|bad| (bad.dependency, bad.source));
        assert_eq!(bad, Some((String::from("b"), ParseError::Range { text: "banana".into() })));
        Ok(())
    }
}
