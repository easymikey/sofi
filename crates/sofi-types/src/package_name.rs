//! Package names and the id of one exact version.

use core::{borrow::Borrow, fmt, str::FromStr};

use crate::{
    pin::Pin,
    range::{ParseError, Version},
};

/// An npm package name: `name` or `@scope/name`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct PackageName(Box<str>);

impl TryFrom<String> for PackageName {
    type Error = ParseError;

    fn try_from(text: String) -> Result<Self, ParseError> {
        text.parse()
    }
}

// Ordered as its text, so gen's reader looks pins up by the name as written.
impl Borrow<str> for PackageName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// `name` or `@scope/name` by npm's rules for old packages: at most 214
/// characters; each part non-empty, not starting with `.` or `_`, of URL-safe
/// characters only, so `sofi::package_dir` never leaves the cache.
impl FromStr for PackageName {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        let parts = text.strip_prefix('@').map(scope_and_name).unwrap_or(Some((None, text)));
        let url_safe = |c: char| c.is_ascii_alphanumeric() || "-._~!*'()".contains(c);
        parts
            .filter(|_| text.len() <= 214)
            .filter(|(scope, name)| scope.iter().chain([name]).all(|p| !p.is_empty()))
            .filter(|(scope, name)| scope.iter().chain([name]).all(|p| !p.starts_with(['.', '_'])))
            .filter(|(scope, name)| scope.iter().chain([name]).all(|p| p.chars().all(url_safe)))
            .map(|_| Self(text.into()))
            .ok_or_else(|| ParseError::PackageName { text: text.to_owned() })
    }
}

impl PackageName {
    /// The `@scope` of a scoped name.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{package_name::PackageName, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!("@lit/task".parse::<PackageName>()?.scope(), Some("@lit"));
    /// assert_eq!("lit".parse::<PackageName>()?.scope(), None);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn scope(&self) -> Option<&str> {
        self.0.split_once('/').map(|(scope, _)| scope)
    }

    /// The name as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{package_name::PackageName, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!("lit".parse::<PackageName>()?.as_str(), "lit");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The scope and name of `scope/name`, the text after a scoped name's `@`.
fn scope_and_name(scoped: &str) -> Option<(Option<&str>, &str)> {
    scoped.split_once('/').map(|(scope, name)| (Some(scope), name))
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One exact version of one package; Display gives `name@version`, as npm
/// writes it.
///
/// # Examples
///
/// ```
/// # use sofi_types::{package_name::{PackageId, PackageName}, range::Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let id = PackageId { name: "lit".parse::<PackageName>()?, version: Version::parse("3.1.0")? };
/// assert_eq!(id.to_string(), "lit@3.1.0");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub struct PackageId {
    /// The package name.
    pub name: PackageName,
    /// The exact version.
    pub version: Version,
}

impl From<(&PackageName, &Pin)> for PackageId {
    fn from((name, pin): (&PackageName, &Pin)) -> Self {
        Self { name: name.clone(), version: pin.version.clone() }
    }
}

impl fmt::Display for PackageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.version)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    fn a_package_name_is_a_plain_name_or_a_scoped_one(
        #[values(
            "lit",
            "@lit/task",
            "@lit/reactive-element",
            "JSONStream",
            "Lit.js",
            "lodash.merge",
            "@a/b-c_d~e"
        )]
        text: &str,
    ) {
        assert_eq!(text.parse::<PackageName>().unwrap().to_string(), text);
    }

    #[rstest]
    fn a_package_name_that_breaks_npm_rules_is_refused(
        #[values(
            "", "Bad Name", ".x", "_x", "@/x", "@a/", "a/b", "@a/b/c", "\u{fc}", "@lit", "..",
            "@a/..", "@../x", "a\\b"
        )]
        text: &str,
    ) {
        assert_eq!(
            text.parse::<PackageName>().unwrap_err().to_string(),
            format!("{text} is not a package name")
        );
    }

    #[rstest]
    #[case::at_most(214, true)]
    #[case::too_long(215, false)]
    fn a_package_name_is_at_most_214_characters(#[case] len: usize, #[case] kept: bool) {
        assert_eq!("a".repeat(len).parse::<PackageName>().is_ok(), kept);
    }

    #[rstest]
    #[case("@lit/reactive-element", Some("@lit"))]
    #[case("lit", None)]
    fn only_a_scoped_name_has_a_scope(#[case] text: &str, #[case] scope: Option<&str>) {
        assert_eq!(text.parse::<PackageName>().unwrap().scope(), scope);
    }
}
