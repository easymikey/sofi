//! Parses library metadata and browser plans from `package.json`.
use alloc::collections::BTreeSet;
use core::{fmt, iter, str::FromStr};
use std::{
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor},
};
use serde_json::Value;

use crate::{
    exports::{BROWSER, PackagePath, browser_export_keys, export_target, safe_url_path},
    package_name::PackageName,
    paths,
    range::{ParseError, Range, Version},
    record::Record,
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
        range_texts.into_iter().map(|(name, text)| (name, text.parse())).collect()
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
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase")]
pub struct PackageJson {
    /// Package name, when present.
    #[serde(default, deserialize_with = "present")]
    pub name: Option<PackageName>,
    /// Package version, when present.
    #[serde(default, deserialize_with = "present")]
    pub version: Option<Version>,
    /// Relative path to `custom-elements.json`.
    #[serde(default, deserialize_with = "present")]
    pub custom_elements: Option<String>,
    /// Published file entries.
    #[serde(default)]
    pub files: Vec<String>,
    /// TypeScript declarations entry (`types` or `typings`).
    #[serde(default, alias = "typings", deserialize_with = "deserialize_optional_string")]
    pub types: Option<String>,
    /// Raw `exports` map or entry target.
    #[serde(default)]
    pub exports: Option<Value>,
    /// Legacy `module` ESM entry string.
    #[serde(default, deserialize_with = "deserialize_optional_string")]
    pub module: Option<String>,
    /// Legacy `main` entry string.
    #[serde(default, deserialize_with = "deserialize_optional_string")]
    pub main: Option<String>,
    /// Stylesheet entry (`style`).
    #[serde(default, deserialize_with = "deserialize_optional_string")]
    pub style: Option<String>,
    /// CDN bundle entry (`unpkg`).
    #[serde(default, deserialize_with = "deserialize_optional_string")]
    pub unpkg: Option<String>,
    /// CDN bundle entry (`jsdelivr`).
    #[serde(default, deserialize_with = "deserialize_optional_string")]
    pub jsdelivr: Option<String>,
    /// Runtime dependencies.
    #[serde(default)]
    pub dependencies: Dependencies,
    /// Peer dependencies.
    #[serde(default)]
    pub peer_dependencies: Dependencies,
    /// Names of optional runtime dependencies (`optionalDependencies`).
    #[serde(default, deserialize_with = "deserialize_dependency_names")]
    pub optional_dependencies: BTreeSet<String>,
    /// Per-peer optionality flags (`peerDependenciesMeta`).
    #[serde(default)]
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(remote = "Self")]
pub struct PeerDependencyMeta {
    /// Marks the peer dependency as optional.
    #[serde(default)]
    pub optional: bool,
}

impl<'de> Deserialize<'de> for PackageJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Remote(#[serde(with = "PackageJson")] PackageJson);

        Record::<Remote>::deserialize(deserializer).map(|Record(Remote(pkg))| pkg)
    }
}

impl<'de> Deserialize<'de> for PeerDependencyMeta {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Remote(#[serde(with = "PeerDependencyMeta")] PeerDependencyMeta);

        Record::<Remote>::deserialize(deserializer).map(|Record(Remote(meta))| meta)
    }
}

// An identity or manifest may be omitted, but an explicit null is not a string.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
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

fn deserialize_optional_string<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(Option::<Value>::deserialize(deserializer)?.and_then(string_if_present))
}

fn string_if_present(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            None
        }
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

fn root_style_export(exports: Option<&Value>) -> Option<PackagePath> {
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
    package
        .unpkg
        .as_deref()
        .or(package.jsdelivr.as_deref())
        .filter(|path| is_min_js_path(path) || is_css_path(path))
        .and_then(|path| path.parse().ok())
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

    /// Returns the browser entry as a validated [`PackagePath`], if it stays inside the package.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package_json::PackageJson;
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pkg: PackageJson = r#"{"main": "./dist/app.js"}"#.parse()?;
    /// assert_eq!(pkg.browser_entry_target().map(|p| p.to_string()).as_deref(), Some("dist/app.js"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn browser_entry_target(&self) -> Option<PackagePath> {
        self.browser_entry().parse().ok()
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

const RUNTIME_EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "json", "css", "wasm"];

/// Returns `true` when `file` carries a default runtime extension vendored by Sofi.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::package_json::is_runtime_file;
/// assert!(is_runtime_file(Path::new("dist/a.js")));
/// assert!(!is_runtime_file(Path::new("dist/a.d.ts")));
/// ```
#[must_use]
pub fn is_runtime_file(file: &Path) -> bool {
    file.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| RUNTIME_EXTENSIONS.contains(&ext))
}

fn is_browser_entry(file: &Path, entry: &str) -> bool {
    file == Path::new(entry)
        && ordinary_package_file(file)
        && (is_runtime_file(file) || (file.extension().is_none() && safe_url_path(entry)))
}

fn lacks_runtime_files<'a>(files: impl IntoIterator<Item = &'a Path>) -> bool {
    !files.into_iter().any(|file| is_runtime_file(file) && file != Path::new("package.json"))
}

/// Holds a lexically normalized path whose UTF-8 components are folded to lowercase.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::package_json::CaseFoldedPath;
/// let folded = CaseFoldedPath::from_path(Path::new("./Dist/Assets"));
/// assert_eq!(folded.as_ref().map(CaseFoldedPath::as_str), Some("dist/assets"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaseFoldedPath(String);

impl_str_newtype!(CaseFoldedPath, doc = "Returns the normalized, case-folded path text.");

impl CaseFoldedPath {
    /// Normalizes `path` lexically and folds UTF-8 components to lowercase, returning `None` if non-UTF-8.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    /// use sofi_types::package_json::CaseFoldedPath;
    /// assert_eq!(CaseFoldedPath::from_path(Path::new("Src/UI.rs")).map(|p| p.to_string()).as_deref(), Some("src/ui.rs"));
    /// ```
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let folded: PathBuf = paths::normal(path).components().map(fold_component).collect();
        folded.to_str().map(|text| Self(text.to_owned()))
    }
}

fn fold_component(part: Component<'_>) -> OsString {
    let name = part.as_os_str();
    name.to_str().map(|text| OsString::from(text.to_lowercase())).unwrap_or_else(|| name.to_owned())
}

/// Collects the browser-loadable entry, export subpaths, and shipped files of a package.
///
/// # Examples
///
/// ```
/// use sofi_types::package_json::BrowserPackagePlan;
/// assert!(BrowserPackagePlan::default().shipped_files.is_empty());
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserPackagePlan {
    /// Bare-specifier entry target when URL-verbatim and present on disk.
    pub entry: Option<PackagePath>,
    /// Concrete export subpaths (without leading `./`) mapped to shipped paths on disk.
    pub subpath_exports: Vec<(String, PackagePath)>,
    /// Package-relative files selected for browser consumption.
    pub shipped_files: BTreeSet<PackagePath>,
}

/// Computes the unified [`BrowserPackagePlan`] from `package`, disk files, and configured assets.
///
/// # Examples
///
/// ```
/// use sofi_types::package_json::{PackageJson, shipped_browser_plan};
/// let plan = shipped_browser_plan(&PackageJson::default(), &[], &[]);
/// assert!(plan.entry.is_none());
/// ```
#[must_use]
pub fn shipped_browser_plan(
    package: &PackageJson,
    available_files: &[PathBuf],
    configured_assets: &[PathBuf],
) -> BrowserPackagePlan {
    let ordinary: Vec<(&Path, PackagePath)> = available_files
        .iter()
        .filter(|file| ordinary_package_file(file))
        .filter_map(|file| to_package_path(file).map(|target| (file.as_path(), target)))
        .collect();
    let declared_entry = package.browser_entry_target();
    let entry = declared_entry.as_ref().filter(|target| {
        target.is_url_verbatim()
            && ordinary.iter().any(|(file, _)| is_browser_entry(file, target.as_str()))
    });
    let has_assets = ordinary.iter().any(|(file, _)| matches_asset(file, configured_assets));
    let has_runtime = !lacks_runtime_files(ordinary.iter().map(|(file, _)| *file));
    if entry.is_none() && !has_assets && !has_runtime {
        return BrowserPackagePlan::default();
    }
    let is_browser_file = |(file, _): &(&Path, PackagePath)| {
        is_runtime_file(file)
            || declared_entry
                .as_ref()
                .is_some_and(|declared| is_browser_entry(file, declared.as_str()))
    };
    let shipped_files = ordinary
        .iter()
        .filter(|item| is_browser_file(item) || matches_asset(item.0, configured_assets))
        .map(|(_, target)| target.clone())
        .collect();
    let url_files: BTreeSet<String> = ordinary
        .iter()
        .filter(|item| item.1.is_url_verbatim() && is_browser_file(item))
        .map(|(_, target)| target.as_str().to_owned())
        .collect();
    let subpath_exports = collect_subpath_exports(package.exports.as_ref(), &url_files);
    BrowserPackagePlan { entry: entry.cloned(), subpath_exports, shipped_files }
}

fn to_package_path(file: &Path) -> Option<PackagePath> {
    let text = file.to_str()?;
    let sep = std::path::MAIN_SEPARATOR;
    if sep == '/' { text.parse().ok() } else { text.replace(sep, "/").parse().ok() }
}

fn matches_asset(file: &Path, configured_assets: &[PathBuf]) -> bool {
    configured_assets.iter().any(|asset| paths::inside(file, asset))
}

fn collect_subpath_exports(
    exports: Option<&Value>,
    url_files: &BTreeSet<String>,
) -> Vec<(String, PackagePath)> {
    let Some(exports) = exports.filter(|value| {
        value.as_object().is_some_and(|entries| entries.keys().any(|key| key.starts_with("./")))
    }) else {
        return Vec::new();
    };
    browser_export_keys(exports, url_files)
        .into_iter()
        .filter_map(|key| {
            let subpath = key.strip_prefix("./").filter(|subpath| safe_url_path(subpath))?;
            let target = export_target(exports, &key, BROWSER)?.parse::<PackagePath>().ok()?;
            (target.as_str() != subpath && url_files.contains(target.as_str()))
                .then(|| (subpath.to_owned(), target))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use alloc::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use rstest::rstest;

    use crate::{
        exports::PackagePath,
        package_json::{
            BrowserPackagePlan, CaseFoldedPath, PackageJson, is_browser_entry, shipped_browser_plan,
        },
        package_name::PackageName,
    };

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
        assert!(required.values().all(|range| range.is_err()));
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

    #[rstest]
    #[case::ordinary("dist/start", true)]
    #[case::dotfile(".notes", false)]
    #[case::nested_hidden("dist/.drafts/start", false)]
    #[case::docs_dir("docs/start", false)]
    fn filters_extensionless_browser_entries(#[case] entry: &str, #[case] allowed: bool) {
        assert_eq!(is_browser_entry(Path::new(entry), entry), allowed);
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
        assert_eq!(manifest.browser_entry_target().unwrap().as_str(), "dist/browser.js");
    }

    #[test]
    fn normalizes_and_case_folds_paths() {
        let folded = CaseFoldedPath::from_path(Path::new("./Dist/Assets/Icons")).unwrap();

        assert_eq!(folded.as_str(), "dist/assets/icons");
    }

    #[test]
    fn builds_unified_browser_package_plan() {
        let pkg: PackageJson = r#"{
            "name": "@acme/kit",
            "exports": {
                ".": { "browser": "./dist/index.js" },
                "./button": "./dist/button.js",
                "./cli": "./dist/cli"
            }
        }"#
        .parse()
        .unwrap();
        let files = [
            "package.json",
            "dist/index.js",
            "dist/button.js",
            "dist/button.d.ts",
            "dist/cli",
            "assets/logo.svg",
            "node_modules/evil/a.js",
            ".hidden/secret.js",
        ]
        .map(PathBuf::from);
        let assets = [PathBuf::from("assets")];

        let plan = shipped_browser_plan(&pkg, &files, &assets);

        assert_eq!(plan.entry.as_ref().map(PackagePath::as_str), Some("dist/index.js"));
        assert_eq!(
            plan.subpath_exports,
            vec![("button".to_owned(), "dist/button.js".parse().unwrap())]
        );
        let shipped: Vec<&str> = plan.shipped_files.iter().map(PackagePath::as_str).collect();
        assert_eq!(
            shipped,
            vec!["assets/logo.svg", "dist/button.js", "dist/index.js", "package.json"]
        );
    }

    #[test]
    fn returns_empty_plan_for_types_only_package() {
        let pkg: PackageJson = r#"{"name": "@types/tiny"}"#.parse().unwrap();
        let files = ["package.json", "index.d.ts"].map(PathBuf::from);

        let plan = shipped_browser_plan(&pkg, &files, &[]);

        assert_eq!(plan, BrowserPackagePlan::default());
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
