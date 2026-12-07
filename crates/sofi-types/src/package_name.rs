//! Package names, npm scopes, and the id of one exact version.
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

use core::{borrow::Borrow, fmt, ops::Deref, str::FromStr};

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
        parse_name(text)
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
        Self::try_from(text.to_owned())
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

fn parse_name(text: String) -> Result<PackageName, ParseError> {
    let valid = text.len() <= 214
        && match text.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| valid_part(scope) && valid_part(name)),
            None => valid_part(&text),
        };
    if valid {
        Ok(PackageName(text.into_boxed_str()))
    } else {
        Err(ParseError::PackageName { text })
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

/// The text is not an npm scope (`@scope`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an npm scope")]
pub struct InvalidNpmScope(String);

/// A validated npm scope (`@scope`), parsed once.
///
/// # Examples
///
/// ```
/// # use sofi_types::package_name::{InvalidNpmScope, NpmScope};
/// # fn main() -> Result<(), InvalidNpmScope> {
/// let scope: NpmScope = "@lit".parse()?;
/// assert_eq!(scope.as_str(), "@lit");
/// assert!("@Scope".parse::<NpmScope>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String")]
pub struct NpmScope(Box<str>);

impl NpmScope {
    /// The scope as written, including its leading `@`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for NpmScope {
    type Error = InvalidNpmScope;

    fn try_from(text: String) -> Result<Self, InvalidNpmScope> {
        parse_scope(text)
    }
}

impl TryFrom<&str> for NpmScope {
    type Error = InvalidNpmScope;

    fn try_from(text: &str) -> Result<Self, InvalidNpmScope> {
        is_valid_scope(text)
            .then(|| Self(text.into()))
            .ok_or_else(|| InvalidNpmScope(text.to_owned()))
    }
}

fn parse_scope(text: String) -> Result<NpmScope, InvalidNpmScope> {
    if is_valid_scope(&text) {
        Ok(NpmScope(text.into_boxed_str()))
    } else {
        Err(InvalidNpmScope(text))
    }
}

impl FromStr for NpmScope {
    type Err = InvalidNpmScope;

    fn from_str(text: &str) -> Result<Self, InvalidNpmScope> {
        Self::try_from(text)
    }
}

impl fmt::Display for NpmScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for NpmScope {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for NpmScope {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for NpmScope {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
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

    #[rstest]
    fn valid_npm_scopes_roundtrip(#[values("@lit", "@acme", "@a-b_c.d~e", "@0")] text: &str) {
        let parsed: NpmScope = text.parse().unwrap();
        assert_eq!(parsed.to_string(), text);
        assert_eq!(parsed.as_str(), text);
        assert_eq!(parsed.as_ref(), text);
        assert_eq!(&*parsed, text);
        assert_eq!(NpmScope::try_from(text).unwrap(), parsed);
        assert_eq!(NpmScope::try_from(text.to_owned()).unwrap(), parsed);
        let roundtrip: NpmScope = parsed.to_string().parse().unwrap();
        assert_eq!(roundtrip, parsed);
        let json = serde_json::to_string(&parsed).unwrap();
        assert_eq!(serde_json::from_str::<NpmScope>(&json).unwrap(), parsed);
    }

    #[rstest]
    fn invalid_npm_scopes_are_rejected_by_from_str_and_serde(
        #[values("", "lit", "@", "@Scope", "@LIT", "@lit/task", "@.a", "@_a", "@a b", "@a\\b")]
        text: &str,
    ) {
        assert!(text.parse::<NpmScope>().is_err(), "expected {text:?} to fail FromStr");
        let quoted = serde_json::to_string(text).unwrap();
        assert!(
            serde_json::from_str::<NpmScope>(&quoted).is_err(),
            "expected {text:?} to fail serde"
        );
    }

    #[test]
    fn npm_scope_respects_max_length() {
        let max = format!("@{}", "a".repeat(213));
        let over = format!("@{}", "a".repeat(214));
        max.parse::<NpmScope>().unwrap();
        over.parse::<NpmScope>().unwrap_err();
    }
}
