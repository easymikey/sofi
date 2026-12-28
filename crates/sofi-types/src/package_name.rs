//! Package names, npm scopes, and the id of one exact version.

#[cfg(feature = "config")]
use alloc::sync::Arc;
use core::{cmp::Ordering, fmt};
#[cfg(feature = "config")]
use std::sync::LazyLock;

#[cfg(feature = "config")]
use url::Url;

#[cfg(feature = "config")]
use crate::registry_url::{RedactedUrl, RegistryUrl};
use crate::{
    pin::Pin,
    range::{ParseError, Version},
};

// Keep the handle small even when a package ID travels inside an error.
// A clone shares both the spelling and its proof of a usable registry base.
#[cfg(feature = "config")]
type Name = Arc<NameWithOrigin>;
#[cfg(not(feature = "config"))]
type Name = Box<str>;

#[cfg(feature = "config")]
struct NameWithOrigin {
    text: Box<str>,
    origin: &'static Url,
}

/// Holds a validated npm package name (`name` or `@scope/name`, at most 214 URL-safe characters).
///
/// # Examples
///
/// ```
/// # use sofi_types::{package_name::PackageName, range::ParseError};
/// # fn main() -> Result<(), ParseError> {
/// let name: PackageName = "@lit/task".parse()?;
/// assert_eq!(name.as_str(), "@lit/task");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct PackageName(Name);

impl PartialEq for PackageName {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for PackageName {}

impl PartialOrd for PackageName {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PackageName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl serde::Serialize for PackageName {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct("PackageName", self.as_str())
    }
}

impl fmt::Debug for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PackageName").field(&self.as_str()).finish()
    }
}

impl_str_newtype!(@str_traits PackageName);
impl_str_newtype!(@parse_traits PackageName, err = ParseError, parse = parse_name);

impl PackageName {
    /// Returns the package name as written.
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
        #[cfg(feature = "config")]
        let text = &self.0.text;
        #[cfg(not(feature = "config"))]
        let text = &self.0;
        text
    }

    #[cfg(feature = "config")]
    pub(crate) fn npm_origin(&self) -> &Url {
        self.0.origin
    }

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
        self.as_str().split_once('/').map(|(scope, _)| scope)
    }
}

/// Splits a bare package specifier into `(package_name, slash_prefixed_subpath)`.
///
/// Scoped names (`@scope/pkg/sub`) split after the second slash; unscoped names
/// (`pkg/sub`) split at the first slash. When there is no subpath, the second
/// element is `""`.
///
/// # Examples
///
/// ```
/// use sofi_types::package_name::split_bare;
///
/// assert_eq!(split_bare("@lion/ui/input.js"), ("@lion/ui", "/input.js"));
/// assert_eq!(split_bare("@material/web"), ("@material/web", ""));
/// assert_eq!(split_bare("lit/decorators.js"), ("lit", "/decorators.js"));
/// ```
#[must_use]
pub fn split_bare(specifier: &str) -> (&str, &str) {
    let slash = usize::from(specifier.starts_with('@'));
    specifier
        .match_indices('/')
        .nth(slash)
        .and_then(|(at, _)| specifier.split_at_checked(at))
        .unwrap_or((specifier, ""))
}

fn parse_name(text: &str) -> Result<PackageName, ParseError> {
    let valid = text.len() <= 214
        && match text.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| is_valid_name_part(scope) && is_valid_name_part(name)),
            None => is_valid_name_part(text),
        };
    if valid {
        #[cfg(feature = "config")]
        let name = Arc::new(NameWithOrigin { text: text.into(), origin: shared_npm_origin()? });
        #[cfg(not(feature = "config"))]
        let name = text.into();
        Ok(PackageName(name))
    } else {
        Err(ParseError::PackageName { text: text.to_owned() })
    }
}

// Url has no infallible constructor. Validate the shared literal once at
// the fallible name boundary so even the const registry can return an owned
// packument Url without parsing or panicking.
#[cfg(feature = "config")]
fn shared_npm_origin() -> Result<&'static Url, ParseError> {
    static ORIGIN: LazyLock<Result<Url, url::ParseError>> =
        LazyLock::new(|| Url::parse(RegistryUrl::npmjs().as_str()));
    ORIGIN.as_ref().map_err(|&reason| ParseError::Url {
        url: RedactedUrl::from(RegistryUrl::npmjs().as_str()),
        reason,
    })
}

fn is_valid_name_part(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with(['.', '_'])
        && part.chars().all(|c| c.is_ascii_alphanumeric() || "-._~!*'()".contains(c))
}

fn is_valid_scope(text: &str) -> bool {
    text.len() <= 214
        && text.strip_prefix('@').is_some_and(|scope| {
            is_valid_name_part(scope) && !scope.bytes().any(|byte| byte.is_ascii_uppercase())
        })
}

/// Rejects text that is not a valid package scope (`@scope`).
///
/// # Examples
///
/// ```
/// use sofi_types::package_name::{InvalidPackageScope, PackageScope};
/// assert!("@Scope".parse::<PackageScope>().is_err());
/// ```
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
    use alloc::collections::BTreeSet;

    use rstest::rstest;

    use crate::package_name::{PackageName, PackageScope};

    #[test]
    fn orders_parsed_and_deserialized_names_consistently() {
        let first = PackageName::try_from("@a/kit").unwrap();
        let same: PackageName = serde_json::from_str(r#""@a/kit""#).unwrap();
        let last = PackageName::try_from("kit").unwrap();

        let keys = BTreeSet::from([first.clone(), same, last]);

        assert_eq!(keys.len(), 2);
        assert_eq!(keys.first(), Some(&first));
        assert_eq!(keys.get("@a/kit"), Some(&first));
    }

    #[rstest]
    #[case::plain("lit")]
    #[case::scoped("@lit/task")]
    #[case::hyphenated("@lit/reactive-element")]
    #[case::legacy_upper("JSONStream")]
    #[case::legacy_mixed("Lit.js")]
    #[case::dotted("lodash.merge")]
    #[case::url_safe_chars("@a/b-c_d~e")]
    fn parses_valid_package_names(#[case] text: &str) {
        let name: PackageName = text.parse().unwrap();

        assert_eq!(name.to_string(), text);
    }

    #[rstest]
    #[case::empty("")]
    #[case::space("Bad Name")]
    #[case::leading_dot(".x")]
    #[case::leading_underscore("_x")]
    #[case::empty_scope("@/x")]
    #[case::empty_name("@a/")]
    #[case::unscoped_slash("a/b")]
    #[case::extra_slash("@a/b/c")]
    #[case::non_ascii("\u{fc}")]
    #[case::bare_scope("@lit")]
    #[case::parent("..")]
    #[case::scoped_parent("@a/..")]
    #[case::parent_scope("@../x")]
    #[case::backslash("a\\b")]
    fn rejects_invalid_package_names(#[case] text: &str) {
        let err = text.parse::<PackageName>().unwrap_err();

        assert_eq!(err.to_string(), format!("{text} is not a package name"));
    }

    #[rstest]
    #[case::at_limit(214, true)]
    #[case::over_limit(215, false)]
    fn enforces_package_name_length_limit(#[case] len: usize, #[case] valid: bool) {
        assert_eq!("a".repeat(len).parse::<PackageName>().is_ok(), valid);
    }

    #[rstest]
    #[case::scoped("@lit/reactive-element", Some("@lit"))]
    #[case::unscoped("lit", None)]
    fn extracts_scope_from_scoped_names(#[case] text: &str, #[case] scope: Option<&str>) {
        let name: PackageName = text.parse().unwrap();

        assert_eq!(name.scope(), scope);
    }

    #[rstest]
    #[case::lit("@lit")]
    #[case::acme("@acme")]
    #[case::punctuated("@a-b_c.d~e")]
    #[case::digit("@0")]
    fn roundtrips_valid_package_scopes(#[case] text: &str) {
        let parsed: PackageScope = text.parse().unwrap();
        let json = serde_json::to_string(&parsed).unwrap();

        assert_eq!(parsed.to_string(), text);
        assert_eq!(parsed.as_str(), text);
        assert_eq!(parsed.as_ref(), text);
        assert_eq!(&*parsed, text);
        assert_eq!(PackageScope::try_from(text).unwrap(), parsed);
        assert_eq!(PackageScope::try_from(text.to_owned()).unwrap(), parsed);
        assert_eq!(serde_json::from_str::<PackageScope>(&json).unwrap(), parsed);
    }

    #[rstest]
    #[case::empty("")]
    #[case::no_at("lit")]
    #[case::bare_at("@")]
    #[case::mixed_case("@Scope")]
    #[case::upper_case("@LIT")]
    #[case::with_package("@lit/task")]
    #[case::leading_dot("@.a")]
    #[case::leading_underscore("@_a")]
    #[case::space("@a b")]
    #[case::backslash("@a\\b")]
    fn rejects_invalid_package_scopes(#[case] text: &str) {
        let quoted = serde_json::to_string(text).unwrap();

        assert!(text.parse::<PackageScope>().is_err(), "expected {text:?} to fail FromStr");
        assert!(
            serde_json::from_str::<PackageScope>(&quoted).is_err(),
            "expected {text:?} to fail serde"
        );
    }

    #[test]
    fn enforces_package_scope_length_limit() {
        let max = format!("@{}", "a".repeat(213));
        let over = format!("@{}", "a".repeat(214));

        assert_eq!(max.parse::<PackageScope>().unwrap().as_str(), max);
        over.parse::<PackageScope>().unwrap_err();
    }
}
