//! The packument of a package, as the resolver reads it: what a registry
//! knows about one package, already parsed.

use alloc::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
use core::{fmt, ops::Deref, str::FromStr};

use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};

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
/// assert!(packument.releases().is_empty());
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Packument {
    /// Every usable release, by version.
    pub(crate) releases: BTreeMap<Version, Rc<Release>>,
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
        releases: BTreeMap<Version, Rc<Release>>,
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
    pub fn releases(&self) -> &BTreeMap<Version, Rc<Release>> {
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

/// A JSON string borrowed from the input when unescaped, or owned when escaped.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct BorrowedStr<'de>(Cow<'de, str>);

impl AsRef<str> for BorrowedStr<'_> {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Deref for BorrowedStr<'_> {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

struct StrVisitor;

impl<'de> Visitor<'de> for StrVisitor {
    type Value = BorrowedStr<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string")
    }

    fn visit_borrowed_str<E: serde::de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(BorrowedStr(Cow::Borrowed(v)))
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(BorrowedStr(Cow::Owned(v.to_owned())))
    }

    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
        Ok(BorrowedStr(Cow::Owned(v)))
    }
}

impl<'de> serde::Deserialize<'de> for BorrowedStr<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(StrVisitor)
    }
}

/// Whether a JSON value is a string, without allocating it.
#[derive(Default)]
struct IsJsonString(bool);

struct AnyStringVisitor;

fn drain_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<IsJsonString, A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}
    Ok(IsJsonString(false))
}

fn drain_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<IsJsonString, A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
    Ok(IsJsonString(false))
}

impl<'de> Visitor<'de> for AnyStringVisitor {
    type Value = IsJsonString;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
        Ok(IsJsonString(false))
    }

    fn visit_i64<E>(self, _v: i64) -> Result<Self::Value, E> {
        Ok(IsJsonString(false))
    }

    fn visit_u64<E>(self, _v: u64) -> Result<Self::Value, E> {
        Ok(IsJsonString(false))
    }

    fn visit_f64<E>(self, _v: f64) -> Result<Self::Value, E> {
        Ok(IsJsonString(false))
    }

    fn visit_str<E>(self, _v: &str) -> Result<Self::Value, E> {
        Ok(IsJsonString(true))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(IsJsonString(false))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)
    }
}

impl<'de> serde::Deserialize<'de> for IsJsonString {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(AnyStringVisitor)
    }
}

/// What a registry sends of one package, as far as the resolver reads it.
#[derive(serde::Deserialize)]
#[serde(rename = "Raw")]
struct RawPackument {
    #[serde(default)]
    versions: ParsedVersions,
    #[serde(default, rename = "dist-tags")]
    dist_tags: LatestTag,
}

/// The `latest` version parsed from `dist-tags`, skipping all other tags.
#[derive(Default)]
struct LatestTag(Option<Version>);

struct DistTagsVisitor;

fn read_dist_tags<'de, A: MapAccess<'de>>(mut map: A) -> Result<LatestTag, A::Error> {
    let mut latest = None;
    while let Some(tag) = map.next_key::<BorrowedStr<'de>>()? {
        latest = read_dist_tag_entry(&tag, &mut map, latest)?;
    }
    Ok(LatestTag(latest))
}

fn read_dist_tag_entry<'de, A: MapAccess<'de>>(
    tag: &str,
    map: &mut A,
    current: Option<Version>,
) -> Result<Option<Version>, A::Error> {
    if tag == "latest" {
        return Ok(Version::parse(&map.next_value::<BorrowedStr<'de>>()?).ok());
    }
    map.next_value::<IgnoredAny>()?;
    Ok(current)
}

impl<'de> Visitor<'de> for DistTagsVisitor {
    type Value = LatestTag;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a dist-tags map")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        read_dist_tags(map)
    }
}

impl<'de> serde::Deserialize<'de> for LatestTag {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(DistTagsVisitor)
    }
}

/// Single-pass folded `versions` map separating verified releases from shasum-only versions.
#[derive(Default)]
struct ParsedVersions {
    releases: BTreeMap<Version, Rc<Release>>,
    shasum_only: BTreeSet<Version>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "single-pass fold of streaming MapAccess entries into BTreeMap/BTreeSet"
)]
fn record_shasum_only(parsed: &mut ParsedVersions, version: Version) {
    if !parsed.releases.contains_key(&version) {
        parsed.shasum_only.insert(version);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "single-pass fold of streaming MapAccess entries into BTreeMap/BTreeSet"
)]
fn record_classified_version(
    parsed: &mut ParsedVersions,
    version: Version,
    classified: ClassifiedRelease,
) {
    match classified {
        ClassifiedRelease::Verified(release) => {
            parsed.shasum_only.remove(&version);
            parsed.releases.insert(version, release);
        }
        ClassifiedRelease::ShasumOnly => record_shasum_only(parsed, version),
        ClassifiedRelease::Unusable => {}
    }
}

fn read_version_entry<'de, A: MapAccess<'de>>(
    parsed: &mut ParsedVersions,
    key: &str,
    map: &mut A,
) -> Result<(), A::Error> {
    let Ok(version) = Version::parse(key) else {
        map.next_value::<IgnoredAny>()?;
        return Ok(());
    };
    let classified = map.next_value::<ClassifiedRelease>()?;
    record_classified_version(parsed, version, classified);
    Ok(())
}

fn read_versions_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<ParsedVersions, A::Error> {
    let mut parsed = ParsedVersions::default();
    while let Some(key) = map.next_key::<BorrowedStr<'de>>()? {
        read_version_entry(&mut parsed, &key, &mut map)?;
    }
    Ok(parsed)
}

struct VersionsVisitor;

impl<'de> Visitor<'de> for VersionsVisitor {
    type Value = ParsedVersions;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a versions map")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        read_versions_map(map)
    }
}

impl<'de> serde::Deserialize<'de> for ParsedVersions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(VersionsVisitor)
    }
}

/// Classification of one valid-version entry in `versions`.
enum ClassifiedRelease {
    Verified(Rc<Release>),
    ShasumOnly,
    Unusable,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(field_identifier, rename_all = "camelCase")]
enum ReleaseField {
    Dependencies,
    PeerDependencies,
    OptionalDependencies,
    PeerDependenciesMeta,
    Dist,
    #[serde(other)]
    Other,
}

#[derive(Default)]
struct ReleaseDeps<'de> {
    dependencies: BTreeMap<BorrowedStr<'de>, BorrowedStr<'de>>,
    peer_dependencies: BTreeMap<BorrowedStr<'de>, BorrowedStr<'de>>,
    optional_dependencies: BTreeMap<BorrowedStr<'de>, BorrowedStr<'de>>,
    peer_dependencies_meta: BTreeMap<BorrowedStr<'de>, RawPeerMeta>,
}

#[derive(Default)]
struct ReleaseBuilder<'de> {
    deps: ReleaseDeps<'de>,
    dist: Option<DistKind>,
}

fn step_release_field<'de, A: MapAccess<'de>>(
    builder: &mut ReleaseBuilder<'de>,
    field: ReleaseField,
    map: &mut A,
) -> Result<(), A::Error> {
    if matches!(builder.dist, Some(DistKind::ShasumOnly | DistKind::Unusable)) {
        map.next_value::<IgnoredAny>()?;
        return Ok(());
    }
    match field {
        ReleaseField::Dependencies => builder.deps.dependencies = map.next_value()?,
        ReleaseField::PeerDependencies => builder.deps.peer_dependencies = map.next_value()?,
        ReleaseField::OptionalDependencies => {
            builder.deps.optional_dependencies = map.next_value()?;
        }
        ReleaseField::PeerDependenciesMeta => {
            builder.deps.peer_dependencies_meta = map.next_value()?;
        }
        ReleaseField::Dist => builder.dist = Some(map.next_value::<DistKind>()?),
        ReleaseField::Other => drop(map.next_value::<IgnoredAny>()?),
    }
    Ok(())
}

fn finish_release(builder: ReleaseBuilder<'_>) -> ClassifiedRelease {
    match builder.dist {
        Some(DistKind::Verified { tarball, integrity }) => {
            build_verified_release(builder.deps, tarball, integrity)
                .map(Rc::new)
                .map(ClassifiedRelease::Verified)
                .unwrap_or(ClassifiedRelease::Unusable)
        }
        Some(DistKind::ShasumOnly) => ClassifiedRelease::ShasumOnly,
        Some(DistKind::Unusable) | None => ClassifiedRelease::Unusable,
    }
}

fn build_verified_release(
    deps: ReleaseDeps<'_>,
    tarball: TarballUrl,
    integrity: Integrity,
) -> Option<Release> {
    let required = required_entries(
        deps.dependencies,
        deps.peer_dependencies,
        |name| deps.optional_dependencies.contains_key(name),
        |name| deps.peer_dependencies_meta.get(name).is_some_and(|meta| meta.optional),
    );
    let parsed = required
        .into_iter()
        .map(|(name, range)| Some((name.parse::<PackageName>().ok()?, range.parse())))
        .collect::<Option<Dependencies>>()?;
    Some(Release { dependencies: parsed, tarball, integrity })
}

fn read_release_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<ClassifiedRelease, A::Error> {
    let mut builder = ReleaseBuilder::default();
    while let Some(field) = map.next_key::<ReleaseField>()? {
        step_release_field(&mut builder, field, &mut map)?;
    }
    Ok(finish_release(builder))
}

struct ReleaseVisitor;

impl<'de> Visitor<'de> for ReleaseVisitor {
    type Value = ClassifiedRelease;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a release object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        read_release_map(map)
    }
}

impl<'de> serde::Deserialize<'de> for ClassifiedRelease {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ReleaseVisitor)
    }
}

/// One entry of `peerDependenciesMeta`.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct RawPeerMeta {
    optional: bool,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum DistField {
    Tarball,
    Integrity,
    Shasum,
    #[serde(other)]
    Other,
}

#[derive(Default)]
struct DistState {
    tarball: Option<TarballUrl>,
    integrity: Option<Integrity>,
    has_integrity_field: bool,
    has_shasum: bool,
}

fn read_dist_integrity<'de, A: MapAccess<'de>>(
    state: &mut DistState,
    map: &mut A,
) -> Result<(), A::Error> {
    let raw = map.next_value::<Option<BorrowedStr<'de>>>()?;
    state.has_integrity_field = raw.is_some();
    state.integrity = raw.and_then(|digest| digest.parse::<Integrity>().ok());
    Ok(())
}

fn step_dist_field<'de, A: MapAccess<'de>>(
    state: &mut DistState,
    field: DistField,
    map: &mut A,
) -> Result<(), A::Error> {
    match field {
        DistField::Tarball => {
            state.tarball = map
                .next_value::<Option<BorrowedStr<'de>>>()?
                .and_then(|url| TarballUrl::try_from(&*url).ok());
        }
        DistField::Integrity => read_dist_integrity(state, map)?,
        DistField::Shasum => state.has_shasum = map.next_value::<IsJsonString>()?.0,
        DistField::Other => drop(map.next_value::<IgnoredAny>()?),
    }
    Ok(())
}

fn finish_dist(state: DistState) -> DistKind {
    if state.has_shasum && !state.has_integrity_field {
        return DistKind::ShasumOnly;
    }
    match (state.tarball, state.integrity) {
        (Some(tarball), Some(integrity)) => DistKind::Verified { tarball, integrity },
        (None, _) | (_, None) => DistKind::Unusable,
    }
}

fn read_dist_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<DistKind, A::Error> {
    let mut state = DistState::default();
    while let Some(field) = map.next_key::<DistField>()? {
        step_dist_field(&mut state, field, &mut map)?;
    }
    Ok(finish_dist(state))
}

enum DistKind {
    Verified { tarball: TarballUrl, integrity: Integrity },
    ShasumOnly,
    Unusable,
}

struct DistVisitor;

impl<'de> Visitor<'de> for DistVisitor {
    type Value = DistKind;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a dist object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        read_dist_map(map)
    }
}

impl<'de> serde::Deserialize<'de> for DistKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(DistVisitor)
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

impl RawPackument {
    fn into_packument(self) -> Packument {
        Packument::new(self.versions.releases, self.versions.shasum_only, self.dist_tags.0)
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
        assert_eq!(packument.releases().len(), 1);
        assert_eq!(packument.latest(), None);
        Ok(())
    }

    #[test]
    fn a_version_with_a_usable_alias_is_not_shasum_only() -> TestResult {
        let packument: Packument = r#"{"versions":{
            "1.0.0":{"dist":{"tarball":"https://r/old.tgz","shasum":"legacy"}},
            "v1.0.0":{"dist":{"tarball":"https://r/new.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}}
        }}"#.parse()?;
        let version = Version::parse("1.0.0")?;
        assert!(packument.releases().contains_key(&version));
        assert!(!packument.shasum_only().contains(&version));
        Ok(())
    }

    #[test]
    fn a_version_with_verified_before_shasum_alias_is_not_shasum_only() -> TestResult {
        let packument: Packument = r#"{"versions":{
            "v1.0.0":{"dist":{"tarball":"https://r/new.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}},
            "1.0.0":{"dist":{"tarball":"https://r/old.tgz","shasum":"legacy"}}
        }}"#.parse()?;
        let version = Version::parse("1.0.0")?;
        assert!(packument.releases().contains_key(&version));
        assert!(!packument.shasum_only().contains(&version));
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
        let release = match serde_json::from_value::<ClassifiedRelease>(metadata.clone())? {
            ClassifiedRelease::Verified(release) => Ok(release),
            ClassifiedRelease::ShasumOnly | ClassifiedRelease::Unusable => Err("missing release"),
        }?;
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
        let release = Rc::new(Release {
            dependencies: Dependencies::default(),
            tarball: TarballUrl::try_from("https://r/x.tgz")?,
            integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?,
        });

        let with_release_latest = Packument::new(
            BTreeMap::from([(v1.clone(), Rc::clone(&release))]),
            BTreeSet::from([v1.clone(), v2.clone()]),
            Some(v1.clone()),
        );
        assert!(with_release_latest.releases().contains_key(&v1));
        assert!(!with_release_latest.shasum_only().contains(&v1));
        assert!(with_release_latest.shasum_only().contains(&v2));
        assert_eq!(with_release_latest.latest(), Some(&v1));

        let with_shasum_latest = Packument::new(
            BTreeMap::from([(v1.clone(), Rc::clone(&release))]),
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
