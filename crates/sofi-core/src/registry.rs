//! Package metadata for dependency resolution.

use alloc::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use core::str::FromStr;

use serde::de::IgnoredAny;
use serde_json::value::RawValue;
use sofi_types::{
    integrity::Integrity,
    package_json::{Dependencies, PeerDependencyMeta},
    package_name::{PackageId, PackageName},
    range::Version,
    record::Record,
    registry_url::{RegistryUrl, TarballUrl},
};

use crate::diagnostics;

/// Why what a registry sent is not a packument.
#[derive(Debug, thiserror::Error)]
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

impl diagnostics::Diagnostic for Error {
    fn details(&self) -> diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Packument { .. } => Details::registered("SOFI0316"),
        }
    }
}

/// What a registry knows about one package.
///
/// # Examples
///
/// ```
/// # use sofi_core::registry::Packument;
/// let packument = Packument::default();
/// assert!(packument.releases().is_empty());
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Packument {
    /// Every usable release, by version.
    pub(crate) releases: BTreeMap<Version, Arc<Release>>,
    /// Published versions with a legacy shasum and no usable release under any version alias.
    pub(crate) shasum_only: BTreeSet<Version>,
    /// The `latest` dist-tag, when it names a release.
    pub(crate) latest: Option<Version>,
}

impl Packument {
    /// Constructs a packument while enforcing its invariants:
    /// `releases ∩ shasum_only == ∅` and `latest ∈ releases ∪ shasum_only`.
    #[must_use]
    pub fn new(
        releases: BTreeMap<Version, Arc<Release>>,
        mut shasum_only: BTreeSet<Version>,
        latest: Option<Version>,
    ) -> Self {
        shasum_only.retain(|version| !releases.contains_key(version));
        let latest = latest
            .filter(|version| releases.contains_key(version) || shasum_only.contains(version));
        Self { releases, shasum_only, latest }
    }

    /// Every usable release, by version.
    #[must_use]
    pub fn releases(&self) -> &BTreeMap<Version, Arc<Release>> {
        &self.releases
    }

    /// Published versions with a legacy shasum and no usable release under any version alias.
    #[must_use]
    pub fn shasum_only(&self) -> &BTreeSet<Version> {
        &self.shasum_only
    }

    /// The `latest` dist-tag, when it names a release or shasum-only version.
    #[must_use]
    pub const fn latest(&self) -> Option<&Version> {
        self.latest.as_ref()
    }
}

/// A release is published, but has no supported digest for its pin.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0} is published with only a legacy shasum")]
pub struct LegacyShasum(pub PackageId);

impl diagnostics::Diagnostic for LegacyShasum {
    fn details(&self) -> diagnostics::Details<'_> {
        diagnostics::Details::registered("SOFI0318")
    }
}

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
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct RawPackument<'a> {
    #[serde(borrow)]
    versions: BTreeMap<Cow<'a, str>, &'a RawValue>,
    #[serde(borrow, deserialize_with = "sofi_types::record::named")]
    dist_tags: RawDistTags<'a>,
}

/// The `latest` tag from `dist-tags`, skipping all other tags.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct RawDistTags<'a> {
    #[serde(borrow)]
    latest: Option<Cow<'a, str>>,
}

/// Classification of one valid-version entry in `versions`.
enum ReleaseStatus {
    Usable(Arc<Release>),
    ShasumOnly,
    Unusable,
}

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawRelease<'a> {
    #[serde(borrow)]
    dist: Option<Record<DistProbe<'a>>>,
    #[serde(borrow)]
    dependencies: Option<&'a RawValue>,
    #[serde(borrow)]
    peer_dependencies: Option<&'a RawValue>,
    #[serde(borrow)]
    optional_dependencies: Option<&'a RawValue>,
    #[serde(borrow)]
    peer_dependencies_meta: Option<&'a RawValue>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct DistProbe<'a> {
    #[serde(borrow)]
    tarball: Option<Cow<'a, str>>,
    #[serde(borrow)]
    integrity: Option<Cow<'a, str>>,
    #[serde(borrow)]
    shasum: Option<&'a RawValue>,
}

enum Distribution {
    Usable(TarballUrl, Integrity),
    ShasumOnly,
    Unusable,
}

impl From<DistProbe<'_>> for Distribution {
    fn from(dist: DistProbe<'_>) -> Self {
        let legacy =
            dist.integrity.is_none() && dist.shasum.is_some_and(|raw| raw.get().starts_with('"'));
        let tarball = dist.tarball.and_then(|url| TarballUrl::try_from(&*url).ok());
        let integrity = dist.integrity.and_then(|digest| digest.parse::<Integrity>().ok());
        match (tarball, integrity) {
            (Some(tarball), Some(integrity)) => Distribution::Usable(tarball, integrity),
            (_, None) if legacy => Distribution::ShasumOnly,
            (None, _) | (_, None) => Distribution::Unusable,
        }
    }
}

fn parse_dependency_map<'de, V: serde::Deserialize<'de>>(
    field: Option<&'de RawValue>,
) -> Result<BTreeMap<Cow<'de, str>, V>, serde_json::Error> {
    match field {
        Some(json) => Ok(serde_json::from_str::<Option<BTreeMap<Cow<'de, str>, V>>>(json.get())?
            .unwrap_or_default()),
        None => Ok(BTreeMap::new()),
    }
}

impl TryFrom<&RawValue> for ReleaseStatus {
    type Error = serde_json::Error;

    fn try_from(release_json: &RawValue) -> Result<Self, Self::Error> {
        // A null release has no distribution and is therefore unusable.
        let raw = serde_json::from_str::<Option<Record<RawRelease<'_>>>>(release_json.get())?
            .map(|Record(raw)| raw)
            .unwrap_or_default();
        let (tarball, integrity) = match raw.dist.map(|Record(dist)| Distribution::from(dist)) {
            Some(Distribution::Usable(tarball, integrity)) => (tarball, integrity),
            Some(Distribution::ShasumOnly) => return Ok(ReleaseStatus::ShasumOnly),
            Some(Distribution::Unusable) | None => return Ok(ReleaseStatus::Unusable),
        };
        let runtime_ranges = parse_dependency_map::<Cow<'_, str>>(raw.dependencies)?;
        let peer_ranges = parse_dependency_map::<Cow<'_, str>>(raw.peer_dependencies)?;
        let optional_dependencies = parse_dependency_map::<IgnoredAny>(raw.optional_dependencies)?;
        let peer_dependencies_meta =
            parse_dependency_map::<PeerDependencyMeta>(raw.peer_dependencies_meta)?;
        let required_ranges = merge_required_ranges(
            runtime_ranges,
            peer_ranges,
            |name| optional_dependencies.contains_key(name),
            |name| peer_dependencies_meta.get(name).is_some_and(|meta| meta.optional),
        );
        let dependencies = required_ranges
            .into_iter()
            .map(|(name, range)| Some((name.parse::<PackageName>().ok()?, range.parse())))
            .collect::<Option<Dependencies>>();
        Ok(dependencies
            .map(|dependencies| Arc::new(Release { dependencies, tarball, integrity }))
            .map(ReleaseStatus::Usable)
            .unwrap_or(ReleaseStatus::Unusable))
    }
}

/// Runtime dependencies take precedence over peers with the same name.
fn merge_required_ranges<K: Ord, V>(
    runtime_ranges: impl IntoIterator<Item = (K, V)>,
    peer_ranges: impl IntoIterator<Item = (K, V)>,
    is_optional: impl Fn(&K) -> bool,
    is_optional_peer: impl Fn(&K) -> bool,
) -> BTreeMap<K, V> {
    peer_ranges
        .into_iter()
        .filter(|(name, _)| !is_optional_peer(name))
        .chain(runtime_ranges)
        .filter(|(name, _)| !is_optional(name))
        .collect()
}

/// Selects required runtime and peer ranges from a local or cached `package.json`.
pub(crate) fn required_dependencies(package_json: &serde_json::Value) -> BTreeMap<&str, &str> {
    let ranges_for = |field: &str| {
        package_json
            .get(field)
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(name, range)| Some((name.as_str(), range.as_str()?)))
    };
    merge_required_ranges(
        ranges_for("dependencies"),
        ranges_for("peerDependencies"),
        |name| package_json.get("optionalDependencies").and_then(|deps| deps.get(*name)).is_some(),
        |name| {
            package_json
                .get("peerDependenciesMeta")
                .and_then(|meta| meta.get(*name)?.get("optional")?.as_bool())
                == Some(true)
        },
    )
}

/// The packument in the JSON of a registry's answer; a release that has no
/// usable version, tarball or digest is left out.
impl FromStr for Packument {
    type Err = serde_json::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let Record(raw): Record<RawPackument<'_>> = serde_json::from_str(text)?;
        let classified = raw
            .versions
            .into_iter()
            .filter_map(|(key, json)| key.parse::<Version>().ok().map(|version| (version, json)))
            .map(|(version, release_json)| Ok((version, ReleaseStatus::try_from(release_json)?)))
            .collect::<Result<Vec<_>, serde_json::Error>>()?;
        let releases = classified.iter().filter_map(usable_release).collect();
        let shasum_only = classified
            .into_iter()
            .filter_map(|(version, entry)| shasum_only_version(version, &entry))
            .collect();
        let latest = raw.dist_tags.latest.and_then(|tag| tag.parse().ok());
        Ok(Self::new(releases, shasum_only, latest))
    }
}

fn usable_release((version, entry): &(Version, ReleaseStatus)) -> Option<(Version, Arc<Release>)> {
    match entry {
        ReleaseStatus::Usable(release) => Some((version.clone(), Arc::clone(release))),
        ReleaseStatus::ShasumOnly | ReleaseStatus::Unusable => None,
    }
}

fn shasum_only_version(version: Version, entry: &ReleaseStatus) -> Option<Version> {
    matches!(entry, ReleaseStatus::ShasumOnly).then_some(version)
}

#[cfg(test)]
mod tests {
    use alloc::{
        collections::{BTreeMap, BTreeSet},
        sync::Arc,
    };

    use serde_json::value::RawValue;
    use sofi_types::{
        package_json::{Dependencies, PackageJson},
        package_name::PackageName,
        range::{ParseError, Version},
        registry_url::TarballUrl,
    };

    use crate::{
        TestResult,
        registry::{Packument, Release, ReleaseStatus, required_dependencies},
    };

    #[rstest::rstest]
    #[case::document("[]")]
    #[case::tags(r#"{"dist-tags":["1.0.0"]}"#)]
    fn guarantee_registry_documents_require_named_fields(#[case] text: &str) {
        assert!(text.parse::<Packument>().unwrap_err().is_data());
    }

    #[rstest::rstest]
    #[case::peer(r#"{"dist":{"tarball":"https://r/x.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="},"peerDependencies":{"lit":"^3"},"peerDependenciesMeta":{"lit":[true]}}"#)]
    #[case::dist(
        r#"{"dist":["https://r/x.tgz","sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]}"#
    )]
    #[case::release(r#"[{"tarball":"https://r/x.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#)]
    fn guarantee_registry_metadata_requires_objects(#[case] release: &str) {
        let json = format!(r#"{{"versions":{{"1.0.0":{release}}}}}"#);
        assert!(json.parse::<Packument>().unwrap_err().is_data());
    }

    #[test]
    fn a_release_without_a_digest_is_left_out_and_latest_must_be_kept()
    -> Result<(), serde_json::Error> {
        let text = r#"{"versions":{
            "1.0.0":{"dist":{"tarball":"https://r/a.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}},
            "2.0.0":{"dist":{"tarball":"https://r/b.tgz"}}},
            "dist-tags":{"latest":"2.0.0"}}"#;
        let packument: Packument = text.parse()?;
        assert_eq!(packument.releases().len(), 1);
        assert_eq!(packument.latest(), None);
        Ok(())
    }

    #[rstest::rstest]
    #[case::shasum_before_verified(r#"{"versions":{
        "1.0.0":{"dist":{"tarball":"https://r/old.tgz","shasum":"legacy"}},
        "v1.0.0":{"dist":{"tarball":"https://r/new.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}}
    }}"#)]
    #[case::verified_before_shasum(r#"{"versions":{
        "v1.0.0":{"dist":{"tarball":"https://r/new.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}},
        "1.0.0":{"dist":{"tarball":"https://r/old.tgz","shasum":"legacy"}}
    }}"#)]
    fn a_version_with_a_usable_alias_is_not_shasum_only(#[case] json: &str) -> TestResult {
        let packument: Packument = json.parse()?;
        let version = Version::parse("1.0.0")?;
        assert!(packument.releases().contains_key(&version));
        assert!(!packument.shasum_only().contains(&version));
        Ok(())
    }

    #[test]
    fn text_that_is_not_json_is_refused() {
        assert_eq!("not json".parse::<Packument>().err().map(|_| ()), Some(()));
    }

    #[test]
    fn path_and_registry_metadata_select_the_same_required_ranges() -> TestResult {
        let metadata = serde_json::json!({
            "dependencies": {"both": "^2", "overridden": "^1"},
            "optionalDependencies": {"overridden": "^3"},
            "peerDependencies": {"both": "^1", "peer": "^4", "missing": "^1"},
            "peerDependenciesMeta": {"both": {"optional": true}, "missing": {"optional": true}},
            "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}
        });
        let local_ranges = required_dependencies(&metadata);
        assert_eq!(local_ranges, BTreeMap::from([("both", "^2"), ("peer", "^4")]));
        let text = metadata.to_string();
        let raw = serde_json::from_str::<&RawValue>(&text)?;
        let release = match ReleaseStatus::try_from(raw)? {
            ReleaseStatus::Usable(release) => Ok(release),
            ReleaseStatus::ShasumOnly | ReleaseStatus::Unusable => Err("missing release"),
        }?;
        let expected = local_ranges
            .into_iter()
            .map(|(name, range)| Ok((name.parse()?, range.parse())))
            .collect::<Result<Dependencies, ParseError>>()?;
        assert_eq!(release.dependencies, expected);
        let pkg: PackageJson = text.parse()?;
        let pkg_deps = pkg
            .required_dependencies()
            .into_iter()
            .map(|(name, range)| (name.clone(), range.clone()))
            .collect::<Dependencies>();
        assert_eq!(pkg_deps, expected);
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
            packument.releases().get(&Version::parse("1.0.0")?).ok_or("1.0.0 is missing")?;
        assert_eq!(
            release.dependencies.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(packument.releases().len(), 1);
        assert_eq!(packument.latest(), Some(&Version::parse("1.0.0")?));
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
            packument.releases().get(&Version::parse("1.0.0")?).ok_or("1.0.0 is missing")?;
        let bad = release.dependencies.get(&"b".parse::<PackageName>()?);
        assert_eq!(bad, Some(&Err(ParseError::Range { text: "banana".into() })));
        assert!(release.dependencies.get(&"a".parse::<PackageName>()?).is_some_and(Result::is_ok));
        Ok(())
    }

    #[test]
    fn invalid_version_keys_skip_dependency_deserialization() -> TestResult {
        let packument: Packument = r#"{"versions": {
            "not-a-version": {
                "dependencies": {"invalid-shape": 123},
                "dist": {"tarball": "https://r/bad.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}
            },
            "1.0.0": {
                "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}
            }
        }}"#
        .parse()?;
        assert_eq!(packument.releases().len(), 1);
        assert!(packument.releases().contains_key(&Version::parse("1.0.0")?));
        Ok(())
    }

    #[test]
    fn early_dist_discard_skips_trailing_dependencies() -> TestResult {
        let packument: Packument = r#"{"versions": {
            "1.0.0": {
                "dist": {"tarball": "https://r/old.tgz", "shasum": "legacy"},
                "dependencies": {"invalid-shape": 123}
            }
        }}"#
        .parse()?;
        let version = Version::parse("1.0.0")?;
        assert!(packument.releases().is_empty());
        assert!(packument.shasum_only().contains(&version));
        Ok(())
    }

    #[test]
    fn json_escaped_version_dist_and_dependency_strings_parse_properly() -> TestResult {
        let packument: Packument = r#"{
            "dist-tags": {"\u006catest": "1.0.\u0030"},
            "versions": {
                "1.0.\u0030": {
                    "dependencies": {"\u0061": "\u005e1"},
                    "dist": {
                        "tarball": "https://r/\u0078.tgz",
                        "integrity": "sha512-\u0065AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
                    }
                }
            }
        }"#
        .parse()?;
        let v1 = Version::parse("1.0.0")?;
        let release = packument.releases().get(&v1).ok_or("1.0.0 is missing")?;
        assert_eq!(packument.latest(), Some(&v1));
        assert_eq!(release.tarball.as_str(), "https://r/x.tgz");
        assert!(release.dependencies.get(&"a".parse::<PackageName>()?).is_some_and(Result::is_ok));
        Ok(())
    }

    #[test]
    fn verified_with_shasum_is_not_shasum_only() -> TestResult {
        let packument: Packument = r#"{"versions": {
            "1.0.0": {
                "dist": {
                    "tarball": "https://r/x.tgz",
                    "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "deadbeef"
                }
            }
        }}"#
        .parse()?;
        let v1 = Version::parse("1.0.0")?;
        assert!(packument.releases().contains_key(&v1));
        assert!(!packument.shasum_only().contains(&v1));
        Ok(())
    }

    #[test]
    fn packument_new_enforces_disjoint_sets_and_valid_latest() -> TestResult {
        let v1 = Version::parse("1.0.0")?;
        let v2 = Version::parse("2.0.0")?;
        let v3 = Version::parse("3.0.0")?;
        let release = Arc::new(Release {
            dependencies: Dependencies::default(),
            tarball: TarballUrl::try_from("https://r/x.tgz")?,
            integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?,
        });

        let with_release_latest = Packument::new(
            BTreeMap::from([(v1.clone(), Arc::clone(&release))]),
            BTreeSet::from([v1.clone(), v2.clone()]),
            Some(v1.clone()),
        );
        assert!(Arc::ptr_eq(with_release_latest.releases().get(&v1).unwrap(), &release));
        assert!(!with_release_latest.shasum_only().contains(&v1));
        assert!(with_release_latest.shasum_only().contains(&v2));
        assert_eq!(with_release_latest.latest(), Some(&v1));

        let with_shasum_latest = Packument::new(
            BTreeMap::from([(v1.clone(), Arc::clone(&release))]),
            BTreeSet::from([v2.clone()]),
            Some(v2.clone()),
        );
        assert_eq!(with_shasum_latest.latest(), Some(&v2));

        let with_missing_latest =
            Packument::new(BTreeMap::from([(v1, release)]), BTreeSet::from([v2]), Some(v3));
        assert_eq!(with_missing_latest.latest(), None);
        Ok(())
    }
}
