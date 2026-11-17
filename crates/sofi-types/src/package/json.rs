//! The package.json of a library, the fields the core reads.

use core::str::FromStr;

use serde::de::IgnoredAny;

use super::{Dependencies, PackageName, Version};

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
/// # use sofi_types::package::PackageJson;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{ParseError, Range};

    #[test]
    fn fields_the_core_does_not_read_are_skipped() {
        let package =
            r#"{"name": "kit", "scripts": {"build": "x"}, "main": "i.js"}"#.parse::<PackageJson>();
        assert!(package.is_ok_and(|package| package.main.is_some() && package.module.is_none()));
    }

    #[test]
    fn a_name_that_is_no_package_name_is_refused() {
        assert!(r#"{"name": "a/b/c"}"#.parse::<PackageJson>().err().is_some());
    }

    #[test]
    fn text_that_is_not_json_says_where() {
        let error = "{\n  \"name\": }".parse::<PackageJson>().err();
        assert_eq!(error.map(|error| error.source.line()), Some(2));
    }

    #[test]
    fn npm_dependency_values_that_are_no_range() {
        let values = ["workspace:*", "file:../kit", "git+https://x.dev/kit.git", "latest"];
        assert!(values.iter().all(|value| value.parse::<Range>().err().is_some()));
    }

    #[test]
    fn a_dependency_that_is_no_range_is_kept_with_its_text() {
        let package: PackageJson = r#"{"dependencies": {"lit": "^3", "x": "workspace:*"},
            "peerDependencies": {"y": "latest"}}"#
            .parse()
            .unwrap();
        let (lit, x, y) = ("lit".parse().unwrap(), "x".parse().unwrap(), "y".parse().unwrap());
        assert!(package.dependencies.get(&lit).is_some_and(Result::is_ok));
        assert_eq!(
            package.dependencies.get(&x),
            Some(&Err(ParseError::Range { text: "workspace:*".to_owned() }))
        );
        assert!(package.peer_dependencies.get(&y).is_some_and(Result::is_err));
    }
}
