//! The names, ranges, digests and URLs of the dependency code, each checked
//! once when parsed, so no function re-checks a string.

use core::{borrow::Borrow, fmt};

// Already parsed and `Ord`; a wrapper would only forward.
pub use nodejs_semver::Version;

/// Why a text is not a name, range, digest or URL of this module.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum ParseError {
    /// The text is not a package name.
    #[error("{text} is not a package name")]
    PackageName {
        /// The refused text.
        text: String,
    },
    /// The text is not an npm range.
    #[error("{text} is not an npm range")]
    Range {
        /// The refused text.
        text: String,
    },
    /// The text has no `sha512-` digest.
    #[error("{text} has no sha512 digest")]
    Integrity {
        /// The refused text.
        text: String,
    },
    /// The URL is neither https nor local http.
    #[error("{url} is not an https URL")]
    #[diagnostic(help("start the URL with https, as in https://npm.acme.dev"))]
    NotHttps {
        /// The refused URL.
        url: Anonymous,
    },
    /// The URL is http to a remote host.
    #[error("{url} would send the token unencrypted")]
    #[diagnostic(help("use https, or http only for localhost, 127.0.0.1 or [::1]"))]
    Insecure {
        /// The refused URL.
        url: Anonymous,
    },
    /// The URL carries a user name or password.
    #[error("the URL {url} carries a user name or password")]
    #[diagnostic(help("remove the user name and password, and put a token in .npmrc"))]
    Credentials {
        /// The refused URL, without the credential.
        url: Anonymous,
    },
}

/// A URL text without the user name and password of its authority, so an
/// error never prints a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anonymous(String);

impl From<&str> for Anonymous {
    fn from(url: &str) -> Self {
        let start = url.find("://").map(|at| at + 3).unwrap_or(0);
        let rest = url.get(start..).unwrap_or_default();
        let userinfo =
            authority(rest).rsplit_once('@').map(|(user, _)| user.len() + 1).unwrap_or(0);
        Self(format!(
            "{}{}",
            url.get(..start).unwrap_or_default(),
            rest.get(userinfo..).unwrap_or_default()
        ))
    }
}

impl fmt::Display for Anonymous {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An npm package name: `name` or `@scope/name`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct PackageName(String);

impl TryFrom<String> for PackageName {
    type Error = ParseError;

    fn try_from(text: String) -> Result<Self, ParseError> {
        Self::try_from(text.as_str())
    }
}

// Ordered as its text, so gen's reader looks pins up by the name as written.
impl Borrow<str> for PackageName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// `name` or `@scope/name`; each part non-empty, not `.` or `..`, without
/// `/` or `\`, so `sofi::package_dir` never leaves the cache.
impl TryFrom<&str> for PackageName {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        let parts = text.strip_prefix('@').map(scope_and_name).unwrap_or(Some((None, text)));
        parts
            .filter(|(scope, name)| scope.iter().chain([name]).all(|part| is_plain(part)))
            .map(|_| Self(text.to_owned()))
            .ok_or_else(|| ParseError::PackageName { text: text.to_owned() })
    }
}

impl PackageName {
    /// The `@scope` of a scoped name.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{PackageName, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(PackageName::try_from("@lit/task")?.scope(), Some("@lit"));
    /// assert_eq!(PackageName::try_from("lit")?.scope(), None);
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
    /// # use sofi_core::package::{PackageName, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(PackageName::try_from("lit")?.as_str(), "lit");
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

/// Whether `part` of a package name stays one plain path component.
fn is_plain(part: &str) -> bool {
    !part.is_empty() && part != "." && part != ".." && !part.contains(['/', '\\'])
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An npm range as written (`^2`) and parsed; Display gives the text, as
/// error messages need.
#[derive(Debug, Clone)]
pub struct Range {
    text: String,
    parsed: nodejs_semver::Range,
}

impl TryFrom<&str> for Range {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        nodejs_semver::Range::parse(text)
            .map(|parsed| Self { text: text.to_owned(), parsed })
            .map_err(|_| ParseError::Range { text: text.to_owned() })
    }
}

impl Range {
    /// Whether `version` satisfies the range.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{Range, ParseError, Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let range = Range::try_from("^2")?;
    /// assert!(range.allows(&"2.1.0".parse::<Version>()?));
    /// assert!(!range.allows(&"3.0.0".parse::<Version>()?));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn allows(&self, version: &Version) -> bool {
        version.satisfies(&self.parsed)
    }

    /// The range as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{Range, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(Range::try_from("^2")?.as_str(), "^2");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

// By text: two spellings of one range stay two asks in a conflict message.
impl PartialEq for Range {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Eq for Range {}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// An SRI string with at least one `sha512-` digest; weaker digests are
/// ignored.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct Integrity(String);

impl TryFrom<String> for Integrity {
    type Error = ParseError;

    fn try_from(text: String) -> Result<Self, ParseError> {
        Self::try_from(text.as_str())
    }
}

impl TryFrom<&str> for Integrity {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        text.split_whitespace()
            .any(|digest| digest.strip_prefix("sha512-").is_some_and(|hash| !hash.is_empty()))
            .then(|| Self(text.to_owned()))
            .ok_or_else(|| ParseError::Integrity { text: text.to_owned() })
    }
}

impl Integrity {
    /// The SRI string as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{Integrity, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(Integrity::try_from("sha512-abc")?.as_str(), "sha512-abc");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One `[pins]` entry of the config file: the exact version of a package of
/// the resolved tree and the digest its tarball must have.
///
/// # Examples
///
/// ```
/// # use sofi_core::package::{Integrity, Pin, ParseError, Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let pin = Pin { version: Version::parse("1.2.0")?, integrity: Integrity::try_from("sha512-x")? };
/// assert_eq!(pin.version.to_string(), "1.2.0");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// The exact version.
    pub version: Version,
    /// The `sha512-<base64>` of the tarball.
    pub integrity: Integrity,
}

/// A registry: https, or http to this machine; no user name or password, no
/// trailing `/`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RegistryUrl(String);

/// `text` without its trailing `/`; `http://` only to this machine, since
/// the token and the packument (with the integrity that gets pinned) would
/// travel unencrypted.
impl TryFrom<&str> for RegistryUrl {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        let url = text.trim_end_matches('/');
        let secure = url.strip_prefix("https://").map(authority);
        let plain = url.strip_prefix("http://").map(authority);
        let host = secure
            .or(plain)
            .filter(|host| !host.is_empty())
            .ok_or_else(|| ParseError::NotHttps { url: Anonymous::from(text) })?;
        anonymous(host, text)?;
        (secure.is_some() || is_loopback(host))
            .then(|| Self(url.to_owned()))
            .ok_or_else(|| ParseError::Insecure { url: Anonymous::from(url) })
    }
}

impl RegistryUrl {
    /// The URL without its trailing `/`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev/")?.as_str(), "https://npm.acme.dev");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The public npm registry.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::RegistryUrl;
    /// assert_eq!(RegistryUrl::npmjs().as_str(), "https://registry.npmjs.org");
    /// ```
    #[must_use]
    pub fn npmjs() -> Self {
        Self("https://registry.npmjs.org".to_owned())
    }

    /// `host[:port]`, for messages.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev:8443/p")?.host(), "npm.acme.dev:8443");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn host(&self) -> &str {
        authority(after_scheme(&self.0))
    }

    /// The `//host/path/` key under which `.npmrc` keeps the token.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev/p")?.token_key(), "//npm.acme.dev/p/");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn token_key(&self) -> String {
        format!("//{}/", after_scheme(&self.0))
    }

    /// The URL of the packument of `name`; a scoped name goes out as
    /// `@scope%2fname`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{PackageName, RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let url = RegistryUrl::npmjs().packument(&PackageName::try_from("@lit/task")?);
    /// assert_eq!(url, "https://registry.npmjs.org/@lit%2ftask");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn packument(&self, name: &PackageName) -> String {
        format!("{}/{}", self.0, name.as_str().replace('/', "%2f"))
    }
}

/// A tarball: https, or http to this machine (a test registry); no user name
/// or password.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TarballUrl(String);

impl TryFrom<&str> for TarballUrl {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        let secure = text.strip_prefix("https://").map(authority);
        let local = text.strip_prefix("http://").map(authority).filter(|host| is_loopback(host));
        let host = secure
            .or(local)
            .filter(|host| !host.is_empty())
            .ok_or_else(|| ParseError::NotHttps { url: Anonymous::from(text) })?;
        anonymous(host, text).map(|()| Self(text.to_owned()))
    }
}

impl TarballUrl {
    /// The `host[:port]` of the URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{TarballUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(TarballUrl::try_from("https://npm.acme.dev/lit.tgz")?.host(), "npm.acme.dev");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn host(&self) -> &str {
        authority(after_scheme(&self.0))
    }

    /// The URL as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::package::{TarballUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let url = "https://npm.acme.dev/lit.tgz";
    /// assert_eq!(TarballUrl::try_from(url)?.as_str(), url);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What follows the scheme of `url`.
pub(crate) fn after_scheme(url: &str) -> &str {
    url.split_once("://").map(|(_, rest)| rest).unwrap_or(url)
}

/// The `host[:port]` (with any user name) at the start of `rest`.
fn authority(rest: &str) -> &str {
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// `Ok` unless `host` of the URL `text` carries a user name or password.
fn anonymous(host: &str, text: &str) -> Result<(), ParseError> {
    (!host.contains('@'))
        .then_some(())
        .ok_or_else(|| ParseError::Credentials { url: Anonymous::from(text) })
}

/// Whether `host` is this machine, with a numeric port if any.
fn is_loopback(host: &str) -> bool {
    let (name, port) = host
        .strip_prefix("[::1]")
        .map(|port| ("::1", port.strip_prefix(':').unwrap_or(port)))
        .unwrap_or_else(|| host.split_once(':').unwrap_or((host, "")));
    matches!(name, "127.0.0.1" | "localhost" | "::1")
        && port.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("lit", true)]
    #[case("@lit/reactive-element", true)]
    #[case("Lit.js", true)]
    #[case("", false)]
    #[case("@lit", false)]
    #[case("@/x", false)]
    #[case("@a/", false)]
    #[case("a/b", false)]
    #[case("@a/b/c", false)]
    #[case("..", false)]
    #[case("@a/..", false)]
    #[case("@../x", false)]
    #[case("a\\b", false)]
    fn a_package_name_is_a_plain_name_or_a_scoped_one(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(PackageName::try_from(text).is_ok(), valid);
    }

    #[rstest]
    #[case("@lit/reactive-element", Some("@lit"))]
    #[case("lit", None)]
    fn only_a_scoped_name_has_a_scope(
        #[case] text: &str,
        #[case] scope: Option<&str>,
    ) -> Result<(), ParseError> {
        assert_eq!(PackageName::try_from(text)?.scope(), scope);
        Ok(())
    }

    #[rstest]
    #[case("^2", true)]
    #[case(">=1 <3 || 4.x", true)]
    #[case("*", true)]
    #[case("banana", false)]
    fn a_range_is_what_npm_reads(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(Range::try_from(text).is_ok(), valid);
    }

    #[rstest]
    #[case("sha512-abc", true)]
    #[case("sha1-x sha512-abc", true)]
    #[case("sha1-abc", false)]
    #[case("sha512-", false)]
    #[case("", false)]
    fn an_integrity_needs_a_sha512_digest(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(Integrity::try_from(text).is_ok(), valid);
    }

    #[rstest]
    #[case("https://npm.acme.dev/private/", "https://npm.acme.dev/private")]
    #[case("http://127.0.0.1:4873", "http://127.0.0.1:4873")]
    #[case("http://localhost:4873/", "http://localhost:4873")]
    #[case("http://[::1]:4873", "http://[::1]:4873")]
    fn a_registry_url_is_https_or_local_http_without_a_trailing_slash(
        #[case] text: &str,
        #[case] kept: &str,
    ) -> Result<(), ParseError> {
        assert_eq!(RegistryUrl::try_from(text)?.0, kept);
        Ok(())
    }

    #[rstest]
    #[case("http://registry.acme.dev/", ParseError::Insecure { url: "http://registry.acme.dev".into() })]
    #[case("ftp://acme.dev", ParseError::NotHttps { url: "ftp://acme.dev".into() })]
    #[case("https:///x", ParseError::NotHttps { url: "https:///x".into() })]
    #[case("https://me:pw@npm.acme.dev", ParseError::Credentials { url: "https://npm.acme.dev".into() })]
    fn a_registry_url_is_refused_for_what_is_wrong_with_it(
        #[case] text: &str,
        #[case] error: ParseError,
    ) {
        assert_eq!(RegistryUrl::try_from(text).err(), Some(error));
    }

    #[rstest]
    #[case("https://npm.acme.dev/lit.tgz", true)]
    #[case("http://127.0.0.1:4873/lit.tgz", true)]
    #[case("http://localhost/lit.tgz", true)]
    #[case("http://[::1]:4873/lit.tgz", true)]
    #[case("http://[::1]:x/lit.tgz", false)]
    #[case("http://registry.acme.dev/lit.tgz", false)]
    #[case("http://127.0.0.1@acme.dev/lit.tgz", false)]
    #[case("http://127.0.0.1:x/lit.tgz", false)]
    #[case("https://me@npm.acme.dev/lit.tgz", false)]
    #[case("file:///lit.tgz", false)]
    fn a_tarball_url_is_https_or_local_http(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(TarballUrl::try_from(text).is_ok(), valid);
    }

    #[rstest]
    #[case("http://ci:TOKEN@nexus.corp/lit.tgz")]
    #[case("ftp://ci:TOKEN@nexus.corp/lit.tgz")]
    #[case("ci:TOKEN@nexus.corp/lit.tgz")]
    #[case("https://ci:TOKEN@nexus.corp/lit.tgz")]
    fn a_url_error_never_shows_the_password(#[case] text: &str) {
        let shown = [TarballUrl::try_from(text).err(), RegistryUrl::try_from(text).err()]
            .into_iter()
            .flatten()
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(shown.contains("nexus.corp") && !shown.contains("TOKEN"), "{shown}");
    }

    #[rstest]
    #[case(PackageName::try_from("a/b").err(), "a/b is not a package name")]
    #[case(Range::try_from("banana").err(), "banana is not an npm range")]
    #[case(Integrity::try_from("sha1-x").err(), "sha1-x has no sha512 digest")]
    #[case(RegistryUrl::try_from("ftp://ci:pw@acme.dev").err(), "ftp://acme.dev is not an https URL")]
    #[case(TarballUrl::try_from("http://ci:pw@nexus.corp/a.tgz").err(), "http://nexus.corp/a.tgz is not an https URL")]
    #[case(RegistryUrl::try_from("http://acme.dev/").err(), "http://acme.dev would send the token unencrypted")]
    #[case(RegistryUrl::try_from("https://me:pw@acme.dev").err(), "the URL https://acme.dev carries a user name or password")]
    fn a_parse_error_names_what_was_refused(#[case] error: Option<ParseError>, #[case] text: &str) {
        assert_eq!(error.map(|error| error.to_string()).as_deref(), Some(text));
    }

    #[test]
    fn a_registry_url_names_its_host_key_and_packuments() -> Result<(), ParseError> {
        let url = RegistryUrl::try_from("https://npm.acme.dev:8443/private/")?;
        assert_eq!(url.host(), "npm.acme.dev:8443");
        assert_eq!(url.token_key(), "//npm.acme.dev:8443/private/");
        assert_eq!(
            url.packument(&PackageName::try_from("@acme/ui")?),
            "https://npm.acme.dev:8443/private/@acme%2fui"
        );
        assert_eq!(RegistryUrl::npmjs().host(), "registry.npmjs.org");
        Ok(())
    }
}
