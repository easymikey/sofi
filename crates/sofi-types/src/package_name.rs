//! Package names, npm scopes, and the id of one exact version.
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

use core::fmt;

use crate::{
    pin::Pin,
    range::{ParseError, Version},
};

/// An npm package name: `name` or `@scope/name`.
///
/// `name` or `@scope/name` by npm's rules for old packages: at most 214
/// characters; each part non-empty, not starting with `.` or `_`, of URL-safe
/// characters only, so `sofi::package_dir` never leaves the cache.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct PackageName(Box<str>);

impl_str_newtype!(PackageName, err = ParseError, parse = parse_name, doc = "The name as written.");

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
}

fn parse_name(text: &str) -> Result<PackageName, ParseError> {
    let valid = text.len() <= 214
        && match text.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| valid_part(scope) && valid_part(name)),
            None => valid_part(text),
        };
    if valid {
        Ok(PackageName(text.into()))
    } else {
        Err(ParseError::PackageName { text: text.to_owned() })
    }
}

fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with(['.', '_'])
        && part.chars().all(|c| c.is_ascii_alphanumeric() || "-._~!*'()".contains(c))
}

fn is_valid_scope(text: &str) -> bool {
    text.len() <= 214
        && text.strip_prefix('@').is_some_and(|scope| {
            valid_part(scope) && !scope.bytes().any(|byte| byte.is_ascii_uppercase())
        })
}

/// The text is not a valid package scope (`@scope`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a package scope")]
pub struct InvalidPackageScope(String);

/// A validated package scope (`@scope`), parsed once.
///
/// # Examples
///
/// ```
/// # use sofi_types::package_name::{InvalidPackageScope, PackageScope};
/// # fn main() -> Result<(), InvalidPackageScope> {
/// let scope: PackageScope = "@lit".parse()?;
/// assert_eq!(scope.as_str(), "@lit");
/// assert!("@Scope".parse::<PackageScope>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String")]
pub struct PackageScope(Box<str>);

impl_str_newtype!(
    PackageScope,
    err = InvalidPackageScope,
    parse = parse_scope,
    doc = "The scope as written, including its leading `@`."
);

fn parse_scope(text: &str) -> Result<PackageScope, InvalidPackageScope> {
    is_valid_scope(text)
        .then(|| PackageScope(text.into()))
        .ok_or_else(|| InvalidPackageScope(text.to_owned()))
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

    #[rstest]
    fn valid_package_scopes_roundtrip(#[values("@lit", "@acme", "@a-b_c.d~e", "@0")] text: &str) {
        let parsed: PackageScope = text.parse().unwrap();
        assert_eq!(parsed.to_string(), text);
        assert_eq!(parsed.as_str(), text);
        assert_eq!(parsed.as_ref(), text);
        assert_eq!(&*parsed, text);
        assert_eq!(PackageScope::try_from(text).unwrap(), parsed);
        assert_eq!(PackageScope::try_from(text.to_owned()).unwrap(), parsed);
        let roundtrip: PackageScope = parsed.to_string().parse().unwrap();
        assert_eq!(roundtrip, parsed);
        let json = serde_json::to_string(&parsed).unwrap();
        assert_eq!(serde_json::from_str::<PackageScope>(&json).unwrap(), parsed);
    }

    #[rstest]
    fn invalid_package_scopes_are_rejected_by_from_str_and_serde(
        #[values("", "lit", "@", "@Scope", "@LIT", "@lit/task", "@.a", "@_a", "@a b", "@a\\b")]
        text: &str,
    ) {
        assert!(text.parse::<PackageScope>().is_err(), "expected {text:?} to fail FromStr");
        let quoted = serde_json::to_string(text).unwrap();
        assert!(
            serde_json::from_str::<PackageScope>(&quoted).is_err(),
            "expected {text:?} to fail serde"
        );
    }

    #[test]
    fn package_scope_respects_max_length() {
        let max = format!("@{}", "a".repeat(213));
        let over = format!("@{}", "a".repeat(214));
        max.parse::<PackageScope>().unwrap();
        over.parse::<PackageScope>().unwrap_err();
    }
}
