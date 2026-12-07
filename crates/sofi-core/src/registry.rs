//! The packument of a package, as the resolver reads it: what a registry
//! knows about one package, already parsed.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
use core::str::FromStr;

use crate::{
    integrity::Integrity,
    package_json::Dependencies,
    package_name::{PackageId, PackageName},
    range::Version,
    registry_url::{RegistryUrl, TarballUrl},
};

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
/// let packument = Packument::default();
/// assert!(packument.releases.is_empty());
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Packument {
    /// Every usable release, by version.
    pub releases: BTreeMap<Version, Rc<Release>>,
    /// Published versions with a legacy shasum and no usable release under any version alias.
    pub shasum_only: BTreeSet<Version>,
    /// The `latest` dist-tag, when it names a release.
    pub latest: Option<Version>,
}

/// A release is published, but has no supported digest for its pin.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
#[error("{0} is published with only a legacy shasum")]
#[diagnostic(help(
    "use a version or registry that provides SHA-256, SHA-384 or SHA-512 in dist.integrity"
))]
pub struct LegacyShasum(pub PackageId);

/// One version of a package.
///
/// # Examples
///
/// ```
/// # use sofi_core::{integrity::Integrity, registry_url::TarballUrl, registry::Release};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let release = Release {
///     dependencies: Default::default(),
///     tarball: TarballUrl::try_from("https://r/x.tgz")?,
///     integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?,
/// };
/// assert_eq!(release.dependencies.iter().count(), 0);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// `dependencies` and `peerDependencies` without the optional ones. A range
    /// that cannot be read is an Err entry: it fails only when the resolver
    /// reaches it.
    pub dependencies: Dependencies,
    /// Where the tarball is served.
    pub tarball: TarballUrl,
    /// The digest the tarball must have.
    pub integrity: Integrity,
}

/// What a registry sends of one package, as far as the resolver reads it.
#[derive(Debug, serde::Deserialize)]
#[serde(rename = "Raw")]
struct RawPackument {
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
    shasum: serde_json::Value,
}

impl RawDist {
    fn has_only_shasum(&self) -> bool {
        self.shasum.is_string() && self.integrity.is_none()
    }
}

/// Runtime dependencies take precedence over peers with the same name.
fn required_entries<K: Ord, V>(
    runtime: impl IntoIterator<Item = (K, V)>,
    peers: impl IntoIterator<Item = (K, V)>,
    optional: impl Fn(&K) -> bool,
    optional_peer: impl Fn(&K) -> bool,
) -> BTreeMap<K, V> {
    peers
        .into_iter()
        .filter(|(name, _)| !optional_peer(name))
        .chain(runtime)
        .filter(|(name, _)| !optional(name))
        .collect()
}

/// Required runtime ranges from a local or cached package.json.
pub(crate) fn required_dependencies(json: &serde_json::Value) -> BTreeMap<&str, &str> {
    let entries = |field: &str| {
        json.get(field)
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(name, range)| Some((name.as_str(), range.as_str()?)))
    };
    required_entries(
        entries("dependencies"),
        entries("peerDependencies"),
        |name| json["optionalDependencies"].get(*name).is_some(),
        |name| {
            json.get("peerDependenciesMeta")
                .and_then(|meta| meta.get(*name)?.get("optional")?.as_bool())
                == Some(true)
        },
    )
}

impl RawRelease {
    /// The release, unless it has no usable tarball URL or no supported digest to
    /// verify it with, or a dependency named by no package name.
    fn into_release(self) -> Option<Release> {
        let tarball = TarballUrl::try_from(self.dist.tarball.as_deref()?).ok()?;
        let integrity = self.dist.integrity.as_deref()?.parse::<Integrity>().ok()?;
        let required = required_entries(
            self.dependencies,
            self.peer_dependencies,
            |name| self.optional_dependencies.contains_key(name),
            |name| self.peer_dependencies_meta.get(name).is_some_and(|meta| meta.optional),
        );
        Some(Release {
            dependencies: required
                .into_iter()
                .map(|(name, range)| Some((name.parse::<PackageName>().ok()?, range.parse())))
                .collect::<Option<_>>()?,
            tarball,
            integrity,
        })
    }
}

/// A `versions` entry as a release, unless its version or release is unusable.
fn parse_release((version, release): (String, RawRelease)) -> Option<(Version, Rc<Release>)> {
    Some((Version::parse(version).ok()?, Rc::new(release.into_release()?)))
}

impl RawPackument {
    fn into_packument(self) -> Packument {
        let mut shasum_only: BTreeSet<_> = self
            .versions
            .iter()
            .filter(|(_, release)| release.dist.has_only_shasum())
            .filter_map(|(version, _)| Version::parse(version).ok())
            .collect();
        let releases: BTreeMap<Version, Rc<Release>> =
            self.versions.into_iter().filter_map(parse_release).collect();
        shasum_only.retain(|version| !releases.contains_key(version));
        let latest = self
            .dist_tags
            .get("latest")
            .and_then(|version| Version::parse(version).ok())
            .filter(|version| releases.contains_key(version) || shasum_only.contains(version));
        Packument { releases, shasum_only, latest }
    }
}

/// The packument in the JSON of a registry's answer; a release that has no
/// usable version, tarball or digest is left out.
impl FromStr for Packument {
    type Err = serde_json::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        serde_json::from_str::<RawPackument>(text).map(RawPackument::into_packument)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::range::ParseError;

    #[test]
    fn a_release_without_a_digest_is_left_out_and_latest_must_be_kept()
    -> Result<(), serde_json::Error> {
        let text = r#"{"versions":{
            "1.0.0":{"dist":{"tarball":"https://r/a.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}},
            "2.0.0":{"dist":{"tarball":"https://r/b.tgz"}}},
            "dist-tags":{"latest":"2.0.0"}}"#;
        let packument: Packument = text.parse()?;
        assert_eq!(packument.releases.len(), 1);
        assert_eq!(packument.latest, None);
        Ok(())
    }

    #[test]
    fn a_version_with_a_usable_alias_is_not_shasum_only() -> TestResult {
        let packument: Packument = r#"{"versions":{
            "1.0.0":{"dist":{"tarball":"https://r/old.tgz","shasum":"legacy"}},
            "v1.0.0":{"dist":{"tarball":"https://r/new.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}}
        }}"#.parse()?;
        let version = Version::parse("1.0.0")?;
        assert!(packument.releases.contains_key(&version));
        assert!(!packument.shasum_only.contains(&version));
        Ok(())
    }

    #[test]
    fn text_that_is_not_json_is_refused() {
        assert_eq!("not json".parse::<Packument>().err().map(|_| ()), Some(()));
    }

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    #[test]
    fn path_and_registry_metadata_select_the_same_required_ranges() -> TestResult {
        let metadata = serde_json::json!({
            "dependencies": {"both": "^2", "overridden": "^1"},
            "optionalDependencies": {"overridden": "^3"},
            "peerDependencies": {"both": "^1", "peer": "^4", "missing": "^1"},
            "peerDependenciesMeta": {"both": {"optional": true}, "missing": {"optional": true}},
            "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}
        });
        let path = required_dependencies(&metadata);
        assert_eq!(path, BTreeMap::from([("both", "^2"), ("peer", "^4")]));
        let release = serde_json::from_value::<RawRelease>(metadata.clone())?
            .into_release()
            .ok_or("missing release")?;
        let expected = path
            .into_iter()
            .map(|(name, range)| Ok((name.parse()?, range.parse())))
            .collect::<Result<Dependencies, ParseError>>()?;
        assert_eq!(release.dependencies, expected);
        Ok(())
    }

    #[test]
    fn a_packument_keeps_runtime_and_peer_dependencies_but_not_optional_ones() -> TestResult {
        let packument: Packument = r#"{"dist-tags": {"latest": "1.0.0"}, "versions": {
              "1.0.0": {
                "dependencies": {"a": "^1", "fsevents": "^2"},
                "optionalDependencies": {"fsevents": "^2"},
                "peerDependencies": {"b": "^2", "c": "^3"},
                "peerDependenciesMeta": {"c": {"optional": true}},
                "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}
              },
              "1.1.0": {"dist": {"tarball": "https://r/y.tgz"}},
              "1.2.0": {"dist": {"tarball": "https://r/z.tgz", "integrity": "sha1-eg=="}},
              "1.3.0": {"dist": {"tarball": "http://r/w.tgz", "integrity": "sha512-dwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}},
              "not-a-version": {"dist": {"tarball": "t", "integrity": "i"}}
            }}"#
        .parse()?;
        let release =
            packument.releases.get(&Version::parse("1.0.0")?).ok_or("1.0.0 is missing")?;
        assert_eq!(
            release.dependencies.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(packument.releases.len(), 1);
        assert_eq!(packument.latest, Some(Version::parse("1.0.0")?));
        Ok(())
    }

    #[test]
    fn a_bad_dependency_range_waits_in_its_entry() -> TestResult {
        let packument: Packument = r#"{"versions": {"1.0.0": {
                "dependencies": {"a": "^1", "b": "banana"},
                "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}
            }}}"#
            .parse()?;
        let release =
            packument.releases.get(&Version::parse("1.0.0")?).ok_or("1.0.0 is missing")?;
        let bad = release.dependencies.get(&"b".parse::<PackageName>()?);
        assert_eq!(bad, Some(&Err(ParseError::Range { text: "banana".into() })));
        assert!(release.dependencies.get(&"a".parse::<PackageName>()?).is_some_and(Result::is_ok));
        Ok(())
    }
}
