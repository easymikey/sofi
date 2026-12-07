//! The package.json of a library, the fields the core reads.

use core::str::FromStr;
use std::path::Path;

use serde::de::IgnoredAny;

use crate::{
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
#[derive(Debug, Clone, serde::Deserialize)]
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
    /// The path of the types entry.
    pub types: Option<String>,
    /// The `exports` map, present or not.
    pub exports: Option<IgnoredAny>,
    /// The `module` entry, present or not.
    pub module: Option<IgnoredAny>,
    /// The `main` entry, present or not.
    pub main: Option<IgnoredAny>,
    /// The packages it needs at run time.
    #[serde(default)]
    pub dependencies: Dependencies,
    /// The packages its user must bring.
    #[serde(default)]
    pub peer_dependencies: Dependencies,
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
pub fn ordinary_package_name(name: &std::ffi::OsStr, directory: bool) -> bool {
    !name.as_encoded_bytes().starts_with(b".")
        && !(directory
            && (name.eq_ignore_ascii_case("node_modules")
                || matches!(name.to_str(), Some("test" | "tests" | "docs" | "__tests__"))))
}

/// Whether an ordinary walk can reach this package-relative regular file.
#[must_use]
pub fn ordinary_package_file(file: &Path) -> bool {
    let normal = |component, directory| matches!(component, std::path::Component::Normal(name) if ordinary_package_name(name, directory));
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
        && (is_runtime_file(file)
            || (file.extension().is_none() && crate::exports::safe_url_path(entry)))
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
}
