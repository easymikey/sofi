//! Parses library metadata from `package.json`.
use alloc::collections::BTreeSet;
use core::{fmt, iter, str::FromStr};
use std::{
    ffi::OsStr,
    path::{Component, Path},
};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};

use crate::{
    exports::{BROWSER, ExportNode, PackagePath, export_target},
    package_name::PackageName,
    range::{ParseError, Range, Version},
    record::named,
};

/// Maps dependency package names to parsed semver [`Range`]s or per-entry [`ParseError`]s.
///
/// # Examples
///
/// ```
/// # use sofi_types::{package_json::Dependencies, package_name::PackageName};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let deps: Dependencies = serde_json::from_str(r#"{"lit": "^3", "x": "workspace:*"}"#)?;
/// assert!(deps.get(&"lit".parse::<PackageName>()?).is_some_and(Result::is_ok));
/// assert!(deps.get(&"x".parse::<PackageName>()?).is_some_and(Result::is_err));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "alloc::collections::BTreeMap<PackageName, String>")]
pub struct Dependencies(alloc::collections::BTreeMap<PackageName, Result<Range, ParseError>>);

impl From<alloc::collections::BTreeMap<PackageName, String>> for Dependencies {
    fn from(range_texts: alloc::collections::BTreeMap<PackageName, String>) -> Self {
        range_texts.into_iter().map(|(name, text)| (name, Range::try_from(text))).collect()
    }
}

impl FromIterator<(PackageName, Result<Range, ParseError>)> for Dependencies {
    fn from_iter<I: IntoIterator<Item = (PackageName, Result<Range, ParseError>)>>(
        iter: I,
    ) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl<'a> IntoIterator for &'a Dependencies {
    type Item = (&'a PackageName, &'a Result<Range, ParseError>);
    type IntoIter = alloc::collections::btree_map::Iter<'a, PackageName, Result<Range, ParseError>>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Dependencies {
    /// Returns the parsed range or error for `name`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{package_json::Dependencies, package_name::PackageName};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let deps: Dependencies = serde_json::from_str(r#"{"lit": "^3"}"#)?;
    /// assert!(deps.get(&"lit".parse::<PackageName>()?).is_some());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn get(&self, name: &PackageName) -> Option<&Result<Range, ParseError>> {
        self.0.get(name)
    }

    /// Iterates over every declared dependency by package name.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package_json::Dependencies;
    /// let deps = Dependencies::default();
    /// assert_eq!(deps.iter().count(), 0);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (&PackageName, &Result<Range, ParseError>)> {
        self.into_iter()
    }
}

/// Reports invalid JSON or an incompatible field shape in `package.json`.
///
/// # Examples
///
/// ```
/// use sofi_types::package_json::PackageJson;
/// assert!("{".parse::<PackageJson>().is_err());
/// ```
#[derive(Debug, thiserror::Error)]
#[error("not a package.json: {source}")]
pub struct NotPackageJson {
    /// Underlying JSON deserialization failure.
    #[from]
    pub source: serde_json::Error,
}

/// Describes which modules must run even when none of their exports are used.
///
/// # Examples
///
/// ```
/// # use sofi_types::package_json::{PackageJson, SideEffects};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let pkg: PackageJson = r#"{"sideEffects":false}"#.parse()?;
/// assert_eq!(pkg.side_effects, SideEffects::None);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SideEffects {
    /// Keep all modules when the field is absent, `true`, or malformed.
    #[default]
    All,
    /// The package declares `false` or an empty list.
    None,
    /// Only files matching these package-relative patterns have side effects.
    Globs(Box<[Box<str>]>),
}

impl<'de> Deserialize<'de> for SideEffects {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Declaration {
            Flag(bool),
            Pattern(Box<str>),
            Patterns(Box<[Box<str>]>),
            Invalid(IgnoredAny),
        }

        Ok(match Declaration::deserialize(deserializer)? {
            Declaration::Flag(false) => Self::None,
            Declaration::Pattern(glob) => Self::Globs(Box::new([glob])),
            Declaration::Patterns(globs) if globs.is_empty() => Self::None,
            Declaration::Patterns(globs) => Self::Globs(globs),
            Declaration::Flag(true) | Declaration::Invalid(_) => Self::All,
        })
    }
}

/// Holds the subset of `package.json` metadata consumed by Sofi.
///
/// # Examples
///
/// ```
/// # use sofi_types::package_json::PackageJson;
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let pkg: PackageJson = r#"{"name": "@acme/kit", "customElements": "cem.json"}"#.parse()?;
/// assert_eq!(pkg.custom_elements.as_deref(), Some("cem.json"));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PackageJson {
    /// Package name, when present.
    pub name: Option<PackageName>,
    /// Package version, when present.
    pub version: Option<Version>,
    /// Relative path to `custom-elements.json`.
    pub custom_elements: Option<String>,
    /// Published file entries.
    pub files: Vec<String>,
    /// TypeScript declarations entry (`types` or `typings`).
    pub types: Option<String>,
    /// Ordered `exports` map or entry target. Only an omitted field is `None`;
    /// explicit `null` keeps the package encapsulated as `Some(ExportNode::Null)`.
    pub exports: Option<ExportNode>,
    /// Module evaluation policy declared in `sideEffects`.
    pub side_effects: SideEffects,
    /// Legacy `module` ESM entry string.
    pub module: Option<String>,
    /// Legacy `main` entry string.
    pub main: Option<String>,
    /// Stylesheet entry (`style`).
    pub style: Option<String>,
    /// CDN bundle entry (`unpkg`).
    pub unpkg: Option<String>,
    /// CDN bundle entry (`jsdelivr`).
    pub jsdelivr: Option<String>,
    /// Runtime dependencies.
    pub dependencies: Dependencies,
    /// Peer dependencies.
    pub peer_dependencies: Dependencies,
    /// Names of optional runtime dependencies (`optionalDependencies`).
    pub optional_dependencies: BTreeSet<String>,
    /// Per-peer optionality flags (`peerDependenciesMeta`).
    pub peer_dependencies_meta: alloc::collections::BTreeMap<String, PeerDependencyMeta>,
}

/// Records per-peer dependency metadata in `peerDependenciesMeta`.
///
/// # Examples
///
/// ```
/// use sofi_types::package_json::PeerDependencyMeta;
/// assert!(!PeerDependencyMeta::default().optional);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeerDependencyMeta {
    /// Marks the peer dependency as optional.
    pub optional: bool,
}

impl<'de> Deserialize<'de> for PackageJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(remote = "PackageJson", default, rename_all = "camelCase")]
        struct Fields {
            #[serde(deserialize_with = "present")]
            name: Option<PackageName>,
            #[serde(deserialize_with = "present")]
            version: Option<Version>,
            #[serde(deserialize_with = "present")]
            custom_elements: Option<String>,
            files: Vec<String>,
            #[serde(alias = "typings", deserialize_with = "deserialize_optional_string")]
            types: Option<String>,
            #[serde(deserialize_with = "present")]
            exports: Option<ExportNode>,
            side_effects: SideEffects,
            #[serde(deserialize_with = "deserialize_optional_string")]
            module: Option<String>,
            #[serde(deserialize_with = "deserialize_optional_string")]
            main: Option<String>,
            #[serde(deserialize_with = "deserialize_optional_string")]
            style: Option<String>,
            #[serde(deserialize_with = "deserialize_optional_string")]
            unpkg: Option<String>,
            #[serde(deserialize_with = "deserialize_optional_string")]
            jsdelivr: Option<String>,
            dependencies: Dependencies,
            peer_dependencies: Dependencies,
            #[serde(deserialize_with = "deserialize_dependency_names")]
            optional_dependencies: BTreeSet<String>,
            peer_dependencies_meta: alloc::collections::BTreeMap<String, PeerDependencyMeta>,
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Remote(#[serde(with = "Fields")] PackageJson);

        named(deserializer).map(|Remote(pkg)| pkg)
    }
}

impl<'de> Deserialize<'de> for PeerDependencyMeta {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Fields {
            #[serde(default)]
            optional: bool,
        }

        named(deserializer).map(|Fields { optional }| Self { optional })
    }
}

/// Deserializes a present field as `T`, leaving only missing fields to `#[serde(default)]`.
///
/// # Errors
///
/// Returns the deserializer error when `T` rejects the value. `T` decides whether `null` is valid.
///
/// # Examples
///
/// ```
/// # use sofi_types::{exports::ExportNode, package_json::present};
/// # fn main() -> serde_json::Result<()> {
/// let mut de = serde_json::Deserializer::from_str("null");
/// assert_eq!(present::<ExportNode, _>(&mut de)?, Some(ExportNode::Null));
/// # Ok(())
/// # }
/// ```
pub fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

struct DependencyNames;

impl<'de> Visitor<'de> for DependencyNames {
    type Value = BTreeSet<String>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a map")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        iter::from_fn(|| map.next_entry::<String, IgnoredAny>().transpose())
            .map(|entry| entry.map(|(key, _)| key))
            .collect()
    }
}

fn deserialize_dependency_names<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeSet<String>, D::Error> {
    deserializer.deserialize_map(DependencyNames)
}

/// Reads a string field, skipping values of any other JSON shape.
///
/// # Errors
///
/// Returns the deserializer error when the value is malformed.
///
/// # Examples
///
/// ```
/// # use sofi_types::package_json::deserialize_optional_string;
/// # fn main() -> serde_json::Result<()> {
/// let mut de = serde_json::Deserializer::from_str(r#"{"browser":"./a.js"}"#);
/// assert_eq!(deserialize_optional_string(&mut de)?, None);
/// # Ok(())
/// # }
/// ```
pub fn deserialize_optional_string<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    deserializer.deserialize_any(OptionalString)
}

struct OptionalString;

impl<'de> Visitor<'de> for OptionalString {
    type Value = Option<String>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a package metadata value")
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Some(v))
    }

    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
        IgnoredAny.visit_map(map).map(|_| None)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, seq: S) -> Result<Self::Value, S::Error> {
        IgnoredAny.visit_seq(seq).map(|_| None)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
}

fn legacy_entry(package: &PackageJson) -> Option<&str> {
    [package.module.as_deref(), package.main.as_deref()]
        .into_iter()
        .flatten()
        .find(|file| !file.is_empty())
}

fn is_css_path(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
}

fn is_min_js_path(path: &str) -> bool {
    path.len() > ".min.js".len()
        && path
            .as_bytes()
            .get(path.len() - ".min.js".len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(b".min.js"))
}

fn parse_css_path(path: Option<&str>) -> Option<PackagePath> {
    path.filter(|candidate| is_css_path(candidate)).and_then(|candidate| candidate.parse().ok())
}

fn root_style_export(exports: Option<&ExportNode>) -> Option<PackagePath> {
    let exports = exports?;
    ["style", "default"]
        .into_iter()
        .filter_map(|condition| export_target(exports, ".", &[condition]))
        .filter(|path| is_css_path(path))
        .find_map(|path| path.parse().ok())
}

fn css_asset_candidate(package: &PackageJson) -> Option<PackagePath> {
    parse_css_path(package.style.as_deref())
        .or_else(|| root_style_export(package.exports.as_ref()))
        .or_else(|| parse_css_path(package.main.as_deref()))
}

fn bundle_asset_candidate(package: &PackageJson) -> Option<PackagePath> {
    [package.unpkg.as_deref(), package.jsdelivr.as_deref()]
        .into_iter()
        .flatten()
        .filter(|path| is_min_js_path(path) || is_css_path(path))
        .find_map(|path| path.parse().ok())
}

fn infer_static_assets(package: &PackageJson) -> Vec<PackagePath> {
    if package.custom_elements.is_some() {
        return Vec::new();
    }
    let css = css_asset_candidate(package);
    let script = bundle_asset_candidate(package).filter(|path| css.as_ref() != Some(path));
    [css, script].into_iter().flatten().collect()
}

impl PackageJson {
    /// Returns the `customElements` manifest path as a validated [`PackagePath`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package_json::PackageJson;
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pkg: PackageJson = r#"{"customElements": "./cem.json"}"#.parse()?;
    /// assert_eq!(pkg.custom_elements_target().map(|p| p.to_string()).as_deref(), Some("cem.json"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn custom_elements_target(&self) -> Option<PackagePath> {
        self.custom_elements.as_deref().and_then(|raw| raw.parse().ok())
    }

    /// Returns the `types` or `typings` path as a validated [`PackagePath`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package_json::PackageJson;
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pkg: PackageJson = r#"{"typings": "./index.d.ts"}"#.parse()?;
    /// assert_eq!(pkg.types_target().map(|p| p.to_string()).as_deref(), Some("index.d.ts"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn types_target(&self) -> Option<PackagePath> {
        self.types.as_deref().and_then(|raw| raw.parse().ok())
    }

    /// Resolves the package's bare-specifier browser entry (`exports["."]` -> `module` -> `main` -> `"index.js"`).
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package_json::PackageJson;
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pkg: PackageJson = r#"{"module": "./dist/mod.js"}"#.parse()?;
    /// assert_eq!(pkg.browser_entry(), "dist/mod.js");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn browser_entry(&self) -> String {
        let exported =
            self.exports.as_ref().and_then(|exports| export_target(exports, ".", BROWSER));
        exported
            .as_deref()
            .or_else(|| legacy_entry(self))
            .unwrap_or("index.js")
            .trim_start_matches("./")
            .to_owned()
    }

    /// Collects required runtime and non-optional peer dependencies, giving `dependencies` precedence.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package_json::PackageJson;
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pkg: PackageJson = r#"{"dependencies": {"lit": "^3"}}"#.parse()?;
    /// assert_eq!(pkg.required_dependencies().len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn required_dependencies(
        &self,
    ) -> alloc::collections::BTreeMap<&PackageName, &Result<Range, ParseError>> {
        self.peer_dependencies
            .iter()
            .filter(|(name, _)| !self.is_optional_peer(name))
            .chain(&self.dependencies)
            .filter(|(name, _)| !self.optional_dependencies.contains(name.as_str()))
            .collect()
    }

    fn is_optional_peer(&self, name: &PackageName) -> bool {
        self.peer_dependencies_meta.get(name.as_str()).is_some_and(|meta| meta.optional)
    }

    /// Infers static CSS or minified JS asset paths when the package is not a custom-element library.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package_json::PackageJson;
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let tokens: PackageJson = r#"{"style": "dist/index.css"}"#.parse()?;
    /// assert_eq!(tokens.inferred_assets().len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn inferred_assets(&self) -> Vec<PackagePath> {
        infer_static_assets(self)
    }
}

impl FromStr for PackageJson {
    type Err = NotPackageJson;

    fn from_str(text: &str) -> Result<Self, NotPackageJson> {
        Ok(serde_json::from_str(text)?)
    }
}

/// Returns `true` when the ordinary package walk includes `name`.
///
/// # Examples
///
/// ```
/// use std::ffi::OsStr;
/// use sofi_types::package_json::ordinary_package_name;
/// assert!(ordinary_package_name(OsStr::new("dist"), true));
/// assert!(!ordinary_package_name(OsStr::new("node_modules"), true));
/// ```
#[must_use]
pub fn ordinary_package_name(name: &OsStr, directory: bool) -> bool {
    !name.as_encoded_bytes().starts_with(b".")
        && !(directory
            && (name.eq_ignore_ascii_case("node_modules")
                || matches!(name.to_str(), Some("test" | "tests" | "docs" | "__tests__"))))
}

/// Returns `true` when an ordinary package walk can reach the package-relative `file`.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::package_json::ordinary_package_file;
/// assert!(ordinary_package_file(Path::new("dist/index.js")));
/// assert!(!ordinary_package_file(Path::new(".hidden/index.js")));
/// ```
#[must_use]
pub fn ordinary_package_file(file: &Path) -> bool {
    let normal = |component, directory| matches!(component, Component::Normal(name) if ordinary_package_name(name, directory));
    let mut parts = file.components();
    parts.next_back().is_some_and(|name| normal(name, false))
        && parts.all(|name| normal(name, true))
}

#[cfg(test)]
mod tests {
    use alloc::collections::BTreeSet;

    use rstest::rstest;

    use crate::{
        exports::{ExportNode, PackagePath},
        package_json::{PackageJson, SideEffects},
        package_name::PackageName,
    };

    #[rstest]
    #[case::omitted("{}", None)]
    #[case::encapsulated(r#"{"exports":null}"#, Some(ExportNode::Null))]
    fn distinguishes_omitted_and_blocked_exports(
        #[case] json: &str,
        #[case] expected: Option<ExportNode>,
    ) {
        assert_eq!(json.parse::<PackageJson>().unwrap().exports, expected);
    }

    #[rstest]
    #[case::none("false", SideEffects::None)]
    #[case::all("true", SideEffects::All)]
    #[case::empty("[]", SideEffects::None)]
    #[case::single(r#""*.css""#, SideEffects::Globs(Box::new(["*.css".into()])))]
    #[case::list(r#"["*.css"]"#, SideEffects::Globs(Box::new(["*.css".into()])))]
    #[case::malformed(r#"["*.css",false]"#, SideEffects::All)]
    fn parses_side_effects(#[case] declaration: &str, #[case] expected: SideEffects) {
        let json = format!(r#"{{"sideEffects":{declaration}}}"#);
        assert_eq!(json.parse::<PackageJson>().unwrap().side_effects, expected);
    }

    #[rstest]
    #[case::default_first(
        r#"{"exports":{"default":"./first.js","browser":"./second.js"}}"#,
        "first.js"
    )]
    #[case::browser_first(
        r#"{"exports":{"browser":"./second.js","default":"./first.js"}}"#,
        "second.js"
    )]
    #[case::nested(
        r#"{"exports":{".":[null,{"import":{"default":"./a.js","browser":"./b.js"}}]}}"#,
        "a.js"
    )]
    #[case::blocked(r#"{"exports":{"browser":null,"default":"./blocked.js"}}"#, "index.js")]
    #[case::unsupported(
        r#"{"exports":{"browser":false,"import":123,"default":"./ok.js"}}"#,
        "ok.js"
    )]
    #[case::empty_module(r#"{"module":"","main":"./main.js"}"#, "main.js")]
    fn browser_entry_follows_declared_conditions(#[case] json: &str, #[case] expected: &str) {
        let package: PackageJson = json.parse().unwrap();
        assert_eq!(package.browser_entry(), expected);
    }

    #[rstest]
    #[case::name(r#"{"name":null}"#)]
    #[case::version(r#"{"version":null}"#)]
    #[case::manifest(r#"{"customElements":null}"#)]
    fn rejects_explicit_null_identity_fields(#[case] invalid: &str) {
        assert_eq!("{}".parse::<PackageJson>().unwrap(), PackageJson::default());

        assert!(invalid.parse::<PackageJson>().unwrap_err().source.is_data());
        assert!(serde_json::from_str::<PackageJson>(invalid).unwrap_err().is_data());
    }

    #[rstest]
    #[case::root_sequence(
        r#"["kit", "1.0.0", "manifest.json", [], null, null, null, null, {}, {}, {}, {}]"#
    )]
    #[case::positional_peer_meta(
        r#"{"peerDependencies":{"lit":"^3"},"peerDependenciesMeta":{"lit":[true]}}"#
    )]
    #[case::optional_not_a_map(r#"{"optionalDependencies":[]}"#)]
    #[case::optional_broken_value(r#"{"optionalDependencies":{"a":[1,]}}"#)]
    fn rejects_non_object_records_and_malformed_maps(#[case] invalid: &str) {
        let err = invalid.parse::<PackageJson>().unwrap_err();

        assert!(err.source.is_data() || err.source.is_syntax());
    }

    #[test]
    fn runtime_dependencies_override_peer_ranges() {
        let package: PackageJson = r#"{
            "peerDependencies": {"lit": "^3"},
            "dependencies": {"lit": "workspace:*"}
        }"#
        .parse()
        .unwrap();

        let required = package.required_dependencies();

        assert_eq!(required.len(), 1);
        assert!(matches!(
            required.values().next(),
            Some(Err(crate::range::ParseError::Range { text })) if text == "workspace:*"
        ));
    }

    #[test]
    fn deduplicates_optional_dependency_keys() {
        let package: PackageJson = r#"{
            "optionalDependencies": {"z": [null, {"inner": true}], "a": false, "z": 1},
            "main": "index.js"
        }"#
        .parse()
        .unwrap();

        assert_eq!(package.optional_dependencies, BTreeSet::from(["a".to_owned(), "z".to_owned()]));
        assert_eq!(package.main.as_deref(), Some("index.js"));
    }

    #[test]
    fn ignores_unread_fields_and_preserves_invalid_ranges() {
        let skipped: PackageJson =
            r#"{"name": "kit", "scripts": {"build": "x"}, "main": "i.js"}"#.parse().unwrap();
        let mixed: PackageJson = r#"{
            "dependencies": {"lit": "^3", "x": "workspace:*"},
            "peerDependencies": {"y": "latest"}
        }"#
        .parse()
        .unwrap();

        let lit: PackageName = "lit".parse().unwrap();
        let x: PackageName = "x".parse().unwrap();
        let y: PackageName = "y".parse().unwrap();

        assert_eq!(skipped.name.as_ref().map(PackageName::as_str), Some("kit"));
        assert_eq!(skipped.main.as_deref(), Some("i.js"));
        assert_eq!(mixed.dependencies.get(&lit).unwrap().as_ref().unwrap().as_str(), "^3");
        assert!(mixed.dependencies.get(&x).unwrap().is_err());
        assert!(mixed.peer_dependencies.get(&y).unwrap().is_err());
    }

    #[rstest]
    #[case::bad_name(
        r#"{"name": "a/b/c"}"#,
        "not a package.json: a/b/c is not a package name at line 1 column 17"
    )]
    #[case::not_json("{\n  \"name\": }", "not a package.json: expected value at line 2 column 11")]
    fn reports_package_json_error_location(#[case] text: &str, #[case] message: &str) {
        let err = text.parse::<PackageJson>().unwrap_err();

        assert_eq!(err.to_string(), message);
    }

    #[test]
    fn parses_typings_alias_and_skips_non_string_entries() {
        let manifest: PackageJson = r#"{
            "name": "kit",
            "typings": "./dist/index.d.ts",
            "main": ["a.js", "b.js"],
            "module": false,
            "exports": { ".": { "browser": "./dist/browser.js" } }
        }"#
        .parse()
        .unwrap();

        assert_eq!(manifest.types_target().unwrap().as_str(), "dist/index.d.ts");
        assert_eq!(manifest.main, None);
        assert_eq!(manifest.module, None);
        assert_eq!(manifest.browser_entry(), "dist/browser.js");
    }

    #[rstest]
    #[case::style_field(r#"{"style": "dist/index.css"}"#, &["dist/index.css"])]
    #[case::main_css(r#"{"main": "dist/index.css"}"#, &["dist/index.css"])]
    #[case::exports_style(
        r#"{"exports": { ".": { "style": "./dist/tokens.css" } }}"#,
        &["dist/tokens.css"],
    )]
    #[case::exports_default_css(
        r#"{"exports": { ".": { "default": "./dist/tokens.css" } }}"#,
        &["dist/tokens.css"],
    )]
    #[case::exports_direct_string_css(r#"{"exports": "./dist/tokens.css"}"#, &["dist/tokens.css"])]
    #[case::unpkg_min_js(r#"{"unpkg": "dist/htmx.min.js"}"#, &["dist/htmx.min.js"])]
    #[case::jsdelivr_min_js(r#"{"jsdelivr": "dist/htmx.min.js"}"#, &["dist/htmx.min.js"])]
    #[case::unpkg_preferred(
        r#"{"unpkg": "a.min.js", "jsdelivr": "b.min.js"}"#,
        &["a.min.js"],
    )]
    #[case::unminified_unpkg(
        r#"{"unpkg": "a.js", "jsdelivr": "b.min.js"}"#,
        &["b.min.js"],
    )]
    #[case::invalid_unpkg_path(
        r#"{"unpkg": "../a.min.js", "jsdelivr": "b.min.js"}"#,
        &["b.min.js"],
    )]
    #[case::css_and_min_js_ordered(
        r#"{"style": "dist/index.css", "unpkg": "dist/bundle.min.js"}"#,
        &["dist/index.css", "dist/bundle.min.js"],
    )]
    #[case::css_and_unpkg_deduplicated(
        r#"{"style": "dist/index.css", "unpkg": "./dist/index.css"}"#,
        &["dist/index.css"],
    )]
    #[case::main_js_ignored(r#"{"main": "index.js"}"#, &[])]
    #[case::custom_elements_suppresses_inference(
        r#"{"customElements": "custom-elements.json", "style": "dist/index.css"}"#,
        &[],
    )]
    fn infers_static_css_and_bundle_assets(#[case] manifest: &str, #[case] expected: &[&str]) {
        let package: PackageJson = manifest.parse().unwrap();

        let assets = package.inferred_assets();

        let actual: Vec<&str> = assets.iter().map(PackagePath::as_str).collect();
        assert_eq!(actual, expected);
    }
}
