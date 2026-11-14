//! The names, ranges, digests and URLs of the dependency code, each checked
//! once when parsed, so no function re-checks a string.

use std::{borrow::Borrow, fmt};

// Already parsed and `Ord`; a wrapper would only forward.
pub(crate) use nodejs_semver::Version;

/// An npm package name: `name` or `@scope/name`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct PackageName(String);

impl TryFrom<String> for PackageName {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text)
    }
}

// Ordered as its text, so gen's reader looks pins up by the name as written.
impl Borrow<str> for PackageName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl PackageName {
    /// `name` or `@scope/name`; each part non-empty, not `.` or `..`, without
    /// `/` or `\`, so `sofi_core::package_dir` never leaves the cache.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let parts = text.strip_prefix('@').map_or(Some((None, text)), scope_and_name);
        parts
            .filter(|(scope, name)| scope.iter().chain([name]).all(|part| is_plain(part)))
            .map(|_| Self(text.to_owned()))
            .ok_or_else(|| format!("{text} is not a package name"))
    }

    /// The `@scope` of a scoped name.
    pub(crate) fn scope(&self) -> Option<&str> {
        self.0.split_once('/').map(|(scope, _)| scope)
    }

    pub(crate) fn as_str(&self) -> &str {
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
pub(crate) struct Range {
    text: String,
    parsed: nodejs_semver::Range,
}

impl Range {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        nodejs_semver::Range::parse(text)
            .map(|parsed| Self { text: text.to_owned(), parsed })
            .map_err(|error| error.to_string())
    }

    pub(crate) fn allows(&self, version: &Version) -> bool {
        version.satisfies(&self.parsed)
    }

    pub(crate) fn as_str(&self) -> &str {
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
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct Integrity(String);

impl TryFrom<String> for Integrity {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text)
    }
}

impl Integrity {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        text.split_whitespace()
            .any(|digest| digest.strip_prefix("sha512-").is_some_and(|hash| !hash.is_empty()))
            .then(|| Self(text.to_owned()))
            .ok_or_else(|| format!("{text} has no sha512 digest"))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// A registry: https, or http to this machine; no user name or password, no
/// trailing `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegistryUrl(String);

impl RegistryUrl {
    /// `text` without its trailing `/`; `http://` only to this machine, since
    /// the token and the packument (with the integrity that gets pinned) would
    /// travel unencrypted.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let url = text.trim_end_matches('/');
        let secure = url.strip_prefix("https://").map(authority);
        let plain = url.strip_prefix("http://").map(authority);
        let host = secure
            .or(plain)
            .filter(|host| !host.is_empty())
            .ok_or_else(|| format!("`{}` is not a registry URL: start it with https://, for example https://npm.acme.dev/", without_userinfo(text)))?;
        anonymous(host)?;
        (secure.is_some() || is_loopback(host))
            .then(|| Self(url.to_owned()))
            .ok_or_else(|| insecure(url))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn npmjs() -> Self {
        Self("https://registry.npmjs.org".to_owned())
    }

    /// `host[:port]`, for messages.
    pub(crate) fn host(&self) -> &str {
        authority(after_scheme(&self.0))
    }

    /// The `//host/path/` key under which `.npmrc` keeps the token.
    pub(crate) fn token_key(&self) -> String {
        format!("//{}/", after_scheme(&self.0))
    }

    /// The URL of the packument of `name`; a scoped name goes out as
    /// `@scope%2fname`.
    pub(crate) fn packument(&self, name: &PackageName) -> String {
        format!("{}/{}", self.0, name.as_str().replace('/', "%2f"))
    }
}

/// A tarball: https, or http to this machine (a test registry); no user name
/// or password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TarballUrl(String);

impl TarballUrl {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let secure = text.strip_prefix("https://").map(authority);
        let local = text.strip_prefix("http://").map(authority).filter(|host| is_loopback(host));
        let host = secure
            .or(local)
            .filter(|host| !host.is_empty())
            .ok_or_else(|| format!("{} is not an https URL", without_userinfo(text)))?;
        anonymous(host).map(|()| Self(text.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// What follows the scheme of `url`.
fn after_scheme(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest)
}

/// The `host[:port]` (with any user name) at the start of `rest`.
fn authority(rest: &str) -> &str {
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// The error of an `http://` registry `url` to another machine.
fn insecure(url: &str) -> String {
    format!(
        "`{url}` is not a secure registry URL: http sends the token and the package list unencrypted\nhelp: use https://, or http only for localhost, 127.0.0.1 or [::1]"
    )
}

/// `url` without the user name and password of its authority, so an error
/// never prints a credential.
fn without_userinfo(url: &str) -> String {
    let start = url.find("://").map_or(0, |at| at + 3);
    let rest = url.get(start..).unwrap_or_default();
    let userinfo = authority(rest).rsplit_once('@').map_or(0, |(user, _)| user.len() + 1);
    format!("{}{}", url.get(..start).unwrap_or_default(), rest.get(userinfo..).unwrap_or_default())
}

/// `Ok` unless `host` of the URL `text` carries a user name or password.
fn anonymous(host: &str) -> Result<(), String> {
    (!host.contains('@')).then_some(()).ok_or_else(|| {
        "a registry URL carries a user name or password: remove it, and put a token in .npmrc"
            .to_owned()
    })
}

/// Whether `host` is this machine, with a numeric port if any.
fn is_loopback(host: &str) -> bool {
    let (name, port) = host.strip_prefix("[::1]").map_or_else(
        || host.split_once(':').unwrap_or((host, "")),
        |port| ("::1", port.strip_prefix(':').unwrap_or(port)),
    );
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
        assert_eq!(PackageName::parse(text).is_ok(), valid);
    }

    #[rstest]
    #[case("@lit/reactive-element", Some("@lit"))]
    #[case("lit", None)]
    fn only_a_scoped_name_has_a_scope(
        #[case] text: &str,
        #[case] scope: Option<&str>,
    ) -> Result<(), String> {
        assert_eq!(PackageName::parse(text)?.scope(), scope);
        Ok(())
    }

    #[rstest]
    #[case("^2", true)]
    #[case(">=1 <3 || 4.x", true)]
    #[case("*", true)]
    #[case("banana", false)]
    fn a_range_is_what_npm_reads(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(Range::parse(text).is_ok(), valid);
    }

    #[rstest]
    #[case("sha512-abc", true)]
    #[case("sha1-x sha512-abc", true)]
    #[case("sha1-abc", false)]
    #[case("sha512-", false)]
    #[case("", false)]
    fn an_integrity_needs_a_sha512_digest(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(Integrity::parse(text).is_ok(), valid);
    }

    #[rstest]
    #[case("https://npm.acme.dev/private/", Ok("https://npm.acme.dev/private".to_owned()))]
    #[case("http://127.0.0.1:4873", Ok("http://127.0.0.1:4873".to_owned()))]
    #[case("http://localhost:4873/", Ok("http://localhost:4873".to_owned()))]
    #[case("http://[::1]:4873", Ok("http://[::1]:4873".to_owned()))]
    #[case(
        "http://registry.acme.dev/",
        Err("`http://registry.acme.dev` is not a secure registry URL: http sends the token and the package list unencrypted\nhelp: use https://, or http only for localhost, 127.0.0.1 or [::1]".to_owned())
    )]
    #[case("ftp://acme.dev", Err("`ftp://acme.dev` is not a registry URL: start it with https://, for example https://npm.acme.dev/".to_owned()))]
    #[case("https:///x", Err("`https:///x` is not a registry URL: start it with https://, for example https://npm.acme.dev/".to_owned()))]
    #[case(
        "https://me:pw@npm.acme.dev",
        Err("a registry URL carries a user name or password: remove it, and put a token in .npmrc".to_owned())
    )]
    fn a_registry_url_is_https_or_local_http_without_a_user_or_trailing_slash(
        #[case] text: &str,
        #[case] parsed: Result<String, String>,
    ) {
        assert_eq!(RegistryUrl::parse(text).map(|url| url.0), parsed);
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
        assert_eq!(TarballUrl::parse(text).is_ok(), valid);
    }

    #[rstest]
    #[case("http://ci:TOKEN@nexus.corp/lit.tgz")]
    #[case("ftp://ci:TOKEN@nexus.corp/lit.tgz")]
    #[case("ci:TOKEN@nexus.corp/lit.tgz")]
    fn a_url_error_never_shows_the_password(#[case] text: &str) {
        let shown = [TarballUrl::parse(text).err(), RegistryUrl::parse(text).err()]
            .map(Option::unwrap_or_default)
            .join("\n");
        assert!(shown.contains("nexus.corp") && !shown.contains("TOKEN"), "{shown}");
    }

    #[test]
    fn a_url_error_keeps_the_host() {
        let error = TarballUrl::parse("http://ci:TOKEN@nexus.corp/lit.tgz").err();
        assert_eq!(error.as_deref(), Some("http://nexus.corp/lit.tgz is not an https URL"));
    }

    #[test]
    fn a_registry_url_names_its_host_key_and_packuments() -> Result<(), String> {
        let url = RegistryUrl::parse("https://npm.acme.dev:8443/private/")?;
        assert_eq!(url.host(), "npm.acme.dev:8443");
        assert_eq!(url.token_key(), "//npm.acme.dev:8443/private/");
        assert_eq!(
            url.packument(&PackageName::parse("@acme/ui")?),
            "https://npm.acme.dev:8443/private/@acme%2fui"
        );
        assert_eq!(RegistryUrl::npmjs().host(), "registry.npmjs.org");
        Ok(())
    }
}
