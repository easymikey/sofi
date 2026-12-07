//! The package.json of a library, the fields the core reads.
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

use alloc::collections::BTreeSet;
use core::{fmt, ops::Deref, str::FromStr};
use std::{
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
};

use crate::{
    exports::{BROWSER, ShippedTarget, browser_export_keys, export_target, safe_url_path},
    package_name::PackageName,
    range::{ParseError, Range, Version},
};

/// The packages a package asks for, by name, each with the range it asks for.
///
/// npm lets a value be `workspace:*`, `file:..`, a git URL or `latest`, which
/// [`Range`] refuses: such an entry is kept as the error with its text, so one
/// odd entry never refuses the whole file.
///
/// # Examples
///
/// ```
/// # use sofi_types::{package_json::Dependencies, package_name::PackageName};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let dependencies: Dependencies =
///     serde_json::from_str(r#"{"lit": "^3", "x": "workspace:*"}"#)?;
/// assert!(dependencies.get(&"lit".parse::<PackageName>()?).is_some_and(Result::is_ok));
/// assert!(dependencies.get(&"x".parse::<PackageName>()?).is_some_and(Result::is_err));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dependencies(alloc::collections::BTreeMap<PackageName, Result<Range, ParseError>>);

impl<'de> serde::Deserialize<'de> for Dependencies {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let range_texts: alloc::collections::BTreeMap<PackageName, String> =
            serde::Deserialize::deserialize(deserializer)?;
        Ok(range_texts.into_iter().map(|(name, text)| (name, text.parse())).collect())
    }
}

impl FromIterator<(PackageName, Result<Range, ParseError>)> for Dependencies {
    fn from_iter<I: IntoIterator<Item = (PackageName, Result<Range, ParseError>)>>(
        iter: I,
    ) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl Dependencies {
    /// The range asked for the package `name`.
    #[must_use]
    pub fn get(&self, name: &PackageName) -> Option<&Result<Range, ParseError>> {
        self.0.get(name)
    }

    /// Every package asked for, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&PackageName, &Result<Range, ParseError>)> {
        self.0.iter()
    }
}

/// A package.json is not JSON, or a field the core reads has the wrong shape.
#[derive(Debug, thiserror::Error)]
#[error("not a package.json: {source}")]
pub struct NotPackageJson {
    /// Where the JSON breaks, and how.
    #[from]
    pub source: serde_json::Error,
}

/// The fields of a package.json the core reads; the rest are skipped.
///
/// `exports`, `module` and `main` are only asked for being there.
///
/// # Examples
///
/// ```
/// # use sofi_types::package_json::PackageJson;
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let package: PackageJson = r#"{
///     "name": "@acme/kit",
///     "version": "1.2.0",
///     "customElements": "custom-elements.json",
///     "dependencies": { "lit": "workspace:*" }
/// }"#
/// .parse()?;
/// assert_eq!(package.name.map(|name| name.to_string()), Some("@acme/kit".to_owned()));
/// assert_eq!(package.custom_elements.as_deref(), Some("custom-elements.json"));
/// assert!(package.main.is_none());
/// assert_eq!(package.dependencies.iter().count(), 1);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageJson {
    /// The package name.
    pub name: Option<PackageName>,
    /// The package version.
    pub version: Option<Version>,
    /// The path of the custom-elements.json a library ships.
    pub custom_elements: Option<String>,
    /// The paths the package publishes.
    #[serde(default)]
    pub files: Vec<String>,
    /// The path of the types entry (`types` or `typings`).
    #[serde(default, alias = "typings", deserialize_with = "lenient_opt_string")]
    pub types: Option<String>,
    /// The `exports` map or entry target, if present.
    #[serde(default)]
    pub exports: Option<serde_json::Value>,
    /// The `module` entry string, if present and a string.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub module: Option<String>,
    /// The `main` entry string, if present and a string.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub main: Option<String>,
    /// The packages it needs at run time.
    #[serde(default)]
    pub dependencies: Dependencies,
    /// The packages its user must bring.
    #[serde(default)]
    pub peer_dependencies: Dependencies,
}

fn lenient_opt_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use serde::Deserialize as _;
    Ok(Option::<serde_json::Value>::deserialize(deserializer)?.and_then(value_to_string))
}

fn value_to_string(value: serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => None,
    }
}

fn entry_fallback(package: &PackageJson) -> Option<&str> {
    [package.module.as_deref(), package.main.as_deref()]
        .into_iter()
        .flatten()
        .find(|file| !file.is_empty())
}

impl PackageJson {
    /// The `customElements` manifest path as a validated [`ShippedTarget`].
    #[must_use]
    pub fn custom_elements_target(&self) -> Option<ShippedTarget> {
        self.custom_elements.as_deref().and_then(|raw| raw.parse().ok())
    }

    /// The `types` / `typings` path as a validated [`ShippedTarget`].
    #[must_use]
    pub fn types_target(&self) -> Option<ShippedTarget> {
        self.types.as_deref().and_then(|raw| raw.parse().ok())
    }

    /// The package's bare-specifier browser entry (`exports["."]` -> `module` -> `main` -> `"index.js"`).
    #[must_use]
    pub fn browser_entry(&self) -> String {
        let exported =
            self.exports.as_ref().and_then(|exports| export_target(exports, ".", BROWSER));
        exported
            .as_deref()
            .or_else(|| entry_fallback(self))
            .unwrap_or("index.js")
            .trim_start_matches("./")
            .to_owned()
    }

    /// The browser entry as a validated [`ShippedTarget`], if it stays safely inside the package.
    #[must_use]
    pub fn browser_entry_target(&self) -> Option<ShippedTarget> {
        self.browser_entry().parse().ok()
    }

    /// Converts the parsed fields back into a JSON object for legacy value-based helpers.
    #[must_use]
    pub fn to_json_value(&self) -> serde_json::Value {
        use serde_json::Value;

        let files = (!self.files.is_empty())
            .then(|| Value::Array(self.files.iter().cloned().map(Value::String).collect()));
        let entries = [
            self.name.as_ref().map(|name| ("name", Value::String(name.as_str().to_owned()))),
            self.version.as_ref().map(|version| ("version", Value::String(version.to_string()))),
            self.custom_elements
                .as_ref()
                .map(|path| ("customElements", Value::String(path.clone()))),
            files.map(|list| ("files", list)),
            self.types.as_ref().map(|path| ("types", Value::String(path.clone()))),
            self.exports.as_ref().map(|exports| ("exports", exports.clone())),
            self.module.as_ref().map(|path| ("module", Value::String(path.clone()))),
            self.main.as_ref().map(|path| ("main", Value::String(path.clone()))),
        ]
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.to_owned(), value))
        .collect::<serde_json::Map<String, Value>>();
        Value::Object(entries)
    }
}

impl FromStr for PackageJson {
    type Err = NotPackageJson;

    fn from_str(text: &str) -> Result<Self, NotPackageJson> {
        Ok(serde_json::from_str(text)?)
    }
}

/// Whether the ordinary package walk includes this file or directory name.
/// Explicit bundle selections use their own, narrower list of paths.
#[must_use]
pub fn ordinary_package_name(name: &OsStr, directory: bool) -> bool {
    !name.as_encoded_bytes().starts_with(b".")
        && !(directory
            && (name.eq_ignore_ascii_case("node_modules")
                || matches!(name.to_str(), Some("test" | "tests" | "docs" | "__tests__"))))
}

/// Whether an ordinary walk can reach this package-relative regular file.
#[must_use]
pub fn ordinary_package_file(file: &Path) -> bool {
    let normal = |component, directory| matches!(component, Component::Normal(name) if ordinary_package_name(name, directory));
    let mut parts = file.components();
    parts.next_back().is_some_and(|name| normal(name, false))
        && parts.all(|name| normal(name, true))
}

/// Extensions a browser loads from a package; sources, declarations, source
/// maps, docs and tests stay behind.
const RUNTIME_EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "json", "css", "wasm"];

/// Whether `file` has one of the runtime extensions that sofi vendors by default.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::package_json::is_runtime_file;
///
/// assert!(is_runtime_file(Path::new("dist/a.js")));
/// assert!(!is_runtime_file(Path::new("dist/a.d.ts")));
/// ```
#[must_use]
pub fn is_runtime_file(file: &Path) -> bool {
    file.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| RUNTIME_EXTENSIONS.contains(&ext))
}

/// Whether the declared browser entry is shipped as a runtime file, including extensionless entries.
#[must_use]
pub fn is_browser_entry(file: &Path, entry: &str) -> bool {
    file == Path::new(entry)
        && ordinary_package_file(file)
        && (is_runtime_file(file) || (file.extension().is_none() && safe_url_path(entry)))
}

/// Whether the package has no runtime files apart from its root `package.json`.
/// For example, a package that contains only declaration files needs no import map entry.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::package_json::lacks_runtime_files;
///
/// assert!(lacks_runtime_files(["package.json", "index.d.ts"].map(Path::new)));
/// assert!(!lacks_runtime_files(["package.json", "button/filled-button.js"].map(Path::new)));
/// ```
#[must_use]
pub fn lacks_runtime_files<'a>(files: impl IntoIterator<Item = &'a Path>) -> bool {
    !files.into_iter().any(|file| is_runtime_file(file) && file != Path::new("package.json"))
}

/// A lexically normalized path whose UTF-8 components are folded to lowercase
/// for case-insensitive containment and overlap checks.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaseFoldedPath(String);

impl CaseFoldedPath {
    /// Normalizes `path` lexically and folds every UTF-8 component to lowercase;
    /// returns `None` if the normalized path is not valid UTF-8.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let folded: PathBuf = crate::paths::normal(path).components().map(fold_component).collect();
        folded.to_str().map(|text| Self(text.to_owned()))
    }

    /// The normalized, case-folded path text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `self` equals `root` or lies inside it under [`crate::paths::inside`].
    #[must_use]
    pub fn is_inside(&self, root: &Self) -> bool {
        crate::paths::inside(Path::new(&self.0), Path::new(&root.0))
    }
}

fn fold_component(part: Component<'_>) -> OsString {
    let name = part.as_os_str();
    name.to_str().map(|text| OsString::from(text.to_lowercase())).unwrap_or_else(|| name.to_owned())
}

impl From<&str> for CaseFoldedPath {
    fn from(text: &str) -> Self {
        Self::from_path(Path::new(text)).unwrap_or_else(|| Self(text.to_lowercase()))
    }
}

impl fmt::Display for CaseFoldedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for CaseFoldedPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Deref for CaseFoldedPath {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// The browser-loadable entry, concrete export subpaths, and shipped files of
/// a package, shared by `import_map` and `vendor`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserPackagePlan {
    /// The package's bare-specifier entry target when URL-verbatim and present on disk.
    pub entry: Option<ShippedTarget>,
    /// Concrete export subpaths (without leading `./`) mapped to shipped targets on disk.
    pub subpath_exports: Vec<(String, ShippedTarget)>,
    /// Every package-relative file selected for browser consumption.
    pub shipped_files: BTreeSet<ShippedTarget>,
}

/// Computes the unified browser package plan from `package`, the relative files
/// present on disk, and any configured asset directories/files.
#[must_use]
pub fn shipped_browser_plan(
    package: &PackageJson,
    available_files: &[PathBuf],
    configured_assets: &[PathBuf],
) -> BrowserPackagePlan {
    let ordinary: Vec<(&Path, ShippedTarget)> = available_files
        .iter()
        .filter(|file| ordinary_package_file(file))
        .filter_map(|file| to_shipped_target(file).map(|target| (file.as_path(), target)))
        .collect();
    let declared_entry = package.browser_entry_target();
    let entry = declared_entry.as_ref().filter(|target| {
        target.is_url_verbatim()
            && ordinary.iter().any(|(file, _)| is_browser_entry(file, target.as_str()))
    });
    let explicit_extensionless = explicit_extensionless_targets(package.exports.as_ref());
    let has_assets = ordinary.iter().any(|(file, _)| matches_asset(file, configured_assets));
    let has_runtime = !lacks_runtime_files(ordinary.iter().map(|(file, _)| *file));
    if entry.is_none() && !has_assets && !has_runtime && explicit_extensionless.is_empty() {
        return BrowserPackagePlan::default();
    }
    let is_browser_file = |(file, target): &(&Path, ShippedTarget)| {
        is_runtime_file(file)
            || declared_entry
                .as_ref()
                .is_some_and(|declared| is_browser_entry(file, declared.as_str()))
            || explicit_extensionless.contains(target)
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

fn to_shipped_target(file: &Path) -> Option<ShippedTarget> {
    let text = file.to_str()?;
    let sep = std::path::MAIN_SEPARATOR;
    if sep == '/' { text.parse().ok() } else { text.replace(sep, "/").parse().ok() }
}

fn matches_asset(file: &Path, configured_assets: &[PathBuf]) -> bool {
    configured_assets.iter().any(|asset| crate::paths::inside(file, asset))
}

fn explicit_extensionless_targets(exports: Option<&serde_json::Value>) -> BTreeSet<ShippedTarget> {
    let Some(map) = exports.and_then(serde_json::Value::as_object) else {
        return BTreeSet::new();
    };
    map.keys()
        .filter(|key| key.starts_with("./") && !key.contains('*'))
        .filter_map(|key| export_target(exports?, key, BROWSER))
        .filter_map(|raw| raw.parse::<ShippedTarget>().ok())
        .filter(|target| {
            target.is_url_verbatim() && Path::new(target.as_str()).extension().is_none()
        })
        .collect()
}

fn collect_subpath_exports(
    exports: Option<&serde_json::Value>,
    url_files: &BTreeSet<String>,
) -> Vec<(String, ShippedTarget)> {
    let Some(exports) = exports.filter(|value| {
        value.as_object().is_some_and(|entries| entries.keys().any(|key| key.starts_with("./")))
    }) else {
        return Vec::new();
    };
    browser_export_keys(exports, url_files)
        .into_iter()
        .filter_map(|key| {
            let subpath = key.strip_prefix("./").filter(|subpath| safe_url_path(subpath))?;
            let target = export_target(exports, &key, BROWSER)?.parse::<ShippedTarget>().ok()?;
            (target.as_str() != subpath && url_files.contains(target.as_str()))
                .then(|| (subpath.to_owned(), target))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use insta::assert_debug_snapshot;
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("dist/start", true)]
    #[case(".notes", false)]
    #[case("dist/.drafts/start", false)]
    #[case("docs/start", false)]
    fn selecting_an_extensionless_entry_does_not_override_walk_exclusions(
        #[case] entry: &str,
        #[case] allowed: bool,
    ) {
        assert_eq!(is_browser_entry(Path::new(entry), entry), allowed);
    }

    #[rstest]
    #[case(
        "unread_fields_skipped",
        r#"{"name": "kit", "scripts": {"build": "x"}, "main": "i.js"}"#
    )]
    #[case(
        "dependency_that_is_no_range",
        r#"{"dependencies": {"lit": "^3", "x": "workspace:*"}, "peerDependencies": {"y": "latest"}}"#
    )]
    fn parses(#[case] name: &str, #[case] text: &str) {
        assert_debug_snapshot!(name, text.parse::<PackageJson>().unwrap());
    }

    #[rstest]
    #[case::bad_name(
        r#"{"name": "a/b/c"}"#,
        "not a package.json: a/b/c is not a package name at line 1 column 17"
    )]
    #[case::not_json("{\n  \"name\": }", "not a package.json: expected value at line 2 column 11")]
    fn a_broken_package_json_says_where(#[case] text: &str, #[case] message: &str) {
        assert_eq!(text.parse::<PackageJson>().unwrap_err().to_string(), message);
    }

    #[test]
    fn typings_alias_and_non_string_main_module_parse_cleanly() {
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
        let as_json = manifest.to_json_value();
        assert_eq!(as_json["types"], "./dist/index.d.ts");
        assert_eq!(as_json["exports"]["."]["browser"], "./dist/browser.js");
    }

    #[test]
    fn case_folded_path_normalizes_and_checks_containment() {
        let root = CaseFoldedPath::from("./Dist/Assets");
        let child = CaseFoldedPath::from("dist/assets/Icons/Logo.svg");
        let sibling = CaseFoldedPath::from("dist/assets2/Logo.svg");
        assert_eq!(root.as_str(), "dist/assets");
        assert!(child.is_inside(&root));
        assert!(!sibling.is_inside(&root));
    }

    #[test]
    fn shipped_browser_plan_unifies_runtime_entry_exports_and_assets() {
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
        assert_eq!(plan.entry.as_ref().map(ShippedTarget::as_str), Some("dist/index.js"));
        assert_eq!(
            plan.subpath_exports,
            vec![
                ("button".to_owned(), "dist/button.js".parse().unwrap()),
                ("cli".to_owned(), "dist/cli".parse().unwrap()),
            ]
        );
        let shipped: Vec<&str> = plan.shipped_files.iter().map(ShippedTarget::as_str).collect();
        assert_eq!(
            shipped,
            vec!["assets/logo.svg", "dist/button.js", "dist/cli", "dist/index.js", "package.json"]
        );
    }

    #[test]
    fn shipped_browser_plan_is_empty_for_types_only_package() {
        let pkg: PackageJson = r#"{"name": "@types/tiny"}"#.parse().unwrap();
        let files = ["package.json", "index.d.ts"].map(PathBuf::from);
        let plan = shipped_browser_plan(&pkg, &files, &[]);
        assert_eq!(plan, BrowserPackagePlan::default());
    }
}
