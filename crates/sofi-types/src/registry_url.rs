//! Registry and tarball URLs, checked once when parsed.

use alloc::{borrow::Cow, sync::Arc};
use core::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
};

use data_encoding::BASE64;
use http::{
    Uri,
    uri::{Authority, InvalidUri, Scheme},
};

use crate::{package_name::PackageName, range::ParseError};

/// Basic-auth payload of `user:pass`; an already-encoded value is only trimmed.
#[must_use]
pub fn encode_basic_auth(auth: &str) -> String {
    let auth = auth.trim();
    if auth.contains(':') { BASE64.encode(auth.as_bytes()) } else { auth.to_owned() }
}

/// URL text for diagnostics, with user information, query, and fragment removed.
///
/// # Examples
///
/// ```
/// use sofi_types::registry_url::RedactedUrl;
///
/// let url = RedactedUrl::from("https://user:pass@npm.example/p?token=secret#fragment");
/// assert_eq!(url.to_string(), "https://npm.example/p");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactedUrl(String);

impl From<&str> for RedactedUrl {
    fn from(text: &str) -> Self {
        let text = text.split(['?', '#']).next().unwrap_or_default();
        Self(without_userinfo(text))
    }
}

// Even malformed, opaque and scheme-relative URLs can carry passwords.
fn without_userinfo(text: &str) -> String {
    let rest = match text.split_once(':') {
        Some((scheme, rest)) if !scheme.contains(['/', '@']) => rest,
        _ => text,
    };
    if rest != text && !rest.starts_with(['/', '\\']) {
        return rest.rsplit_once('@').map(|(_, tail)| tail).unwrap_or(text).to_owned();
    }
    let rest = rest.trim_start_matches(['/', '\\']);
    let authority = rest.split('/').next().unwrap_or_default();
    let Some((_, host)) = authority.rsplit_once('@') else {
        return text.to_owned();
    };
    let prefix = text.strip_suffix(rest).unwrap_or_default();
    let path = rest.strip_prefix(authority).unwrap_or_default();
    format!("{prefix}{host}{path}")
}

impl fmt::Display for RedactedUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Describes a malformed package URL without retaining the input.
///
/// # Examples
///
/// ```
/// use sofi_types::{range::ParseError, registry_url::RegistryUrl};
/// let result = "https://npm.example:bad".parse::<RegistryUrl>();
/// assert!(matches!(result, Err(ParseError::Url { .. })));
/// ```
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct InvalidUrl {
    message: &'static str,
    #[source]
    source: Option<InvalidUri>,
}

// InvalidUri has no equality contract; compare the domain reason.
impl PartialEq for InvalidUrl {
    fn eq(&self, other: &Self) -> bool {
        self.message == other.message
    }
}

impl Eq for InvalidUrl {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Registry,
    Tarball,
}

fn parse_url(text: &str, target: Target) -> Result<String, ParseError> {
    let malformed = |message, source| ParseError::Url {
        url: RedactedUrl::from(text),
        reason: Arc::new(InvalidUrl { message, source }),
    };
    let redacted = || {
        RedactedUrl::from(match target {
            Target::Registry => text.trim_end_matches('/'),
            Target::Tarball => text,
        })
    };
    // Uri silently discards fragments, including an empty trailing '#'.
    if text.contains('#') {
        return Err(match target {
            Target::Registry => ParseError::RegistryQueryOrFragment { url: redacted() },
            Target::Tarball => malformed("tarball URL contains a fragment", None),
        });
    }
    let scheme = text
        .split_once(':')
        .and_then(|(name, _)| name.parse::<Scheme>().ok())
        .ok_or_else(|| malformed("relative URL without a base", None))?;
    if scheme != Scheme::HTTP && scheme != Scheme::HTTPS {
        return Err(ParseError::UnsupportedOrigin { url: redacted() });
    }
    let uri = Uri::try_from(text).map_err(|error| malformed("invalid URI syntax", Some(error)))?;
    let authority = uri
        .authority()
        .filter(|_| uri.scheme().is_some())
        .ok_or_else(|| malformed("missing authority", None))?;
    let (host, local) =
        normalized_host(authority.host()).ok_or_else(|| malformed("invalid host", None))?;
    let port = normalized_port(authority, &scheme)
        .ok_or_else(|| malformed("invalid port number", None))?;
    let insecure = scheme == Scheme::HTTP && !local;
    if insecure && target == Target::Tarball {
        return Err(ParseError::UnsupportedOrigin { url: redacted() });
    }
    if authority.as_str().contains('@') {
        return Err(ParseError::Credentials { url: redacted() });
    }
    if insecure {
        return Err(ParseError::Insecure { url: redacted() });
    }
    let path = normalized_path(uri.path());
    match (target, uri.query()) {
        (Target::Registry, Some(_)) => Err(ParseError::RegistryQueryOrFragment { url: redacted() }),
        (Target::Registry, None) => {
            Ok(format!("{scheme}://{host}{port}{}", path.trim_end_matches('/')))
        }
        (Target::Tarball, Some(query)) => Ok(format!("{scheme}://{host}{port}{path}?{query}")),
        (Target::Tarball, None) => Ok(format!("{scheme}://{host}{port}{path}")),
    }
}

// Only these exact loopback addresses may receive tokens over plaintext HTTP.
fn normalized_host(host: &str) -> Option<(String, bool)> {
    if let Some(address) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let ip = address.parse::<Ipv6Addr>().ok()?;
        return Some((format!("[{ip}]"), ip == Ipv6Addr::LOCALHOST));
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    if name.len() > 253 || !name.split('.').all(valid_dns_label) {
        return None;
    }
    // URL parsers can interpret numeric suffixes as non-canonical IPv4 addresses.
    let last = name.rsplit('.').next()?;
    let hex = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"));
    if last.bytes().all(|b| b.is_ascii_digit())
        || hex.is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        let ip = name.parse::<Ipv4Addr>().ok()?;
        return Some((ip.to_string(), ip == Ipv4Addr::LOCALHOST));
    }
    Some((name.to_ascii_lowercase(), name.eq_ignore_ascii_case("localhost")))
}

fn valid_dns_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

// Authority::port_u16 returns None for both absent and malformed ports.
fn normalized_port(authority: &Authority, scheme: &Scheme) -> Option<String> {
    let target = authority.as_str().rsplit('@').next()?;
    let suffix = target.strip_prefix(authority.host())?;
    if suffix.is_empty() || suffix == ":" {
        return Some(String::new());
    }
    let digits = suffix.strip_prefix(':')?;
    let port = authority.port_u16().filter(|_| digits.bytes().all(|b| b.is_ascii_digit()))?;
    let default = if scheme == &Scheme::HTTPS { 443 } else { 80 };
    Some(if port == default { String::new() } else { format!(":{port}") })
}

fn path_segment(segment: &str) -> &str {
    if segment.eq_ignore_ascii_case("%2e") {
        "."
    } else if segment.eq_ignore_ascii_case(".%2e")
        || segment.eq_ignore_ascii_case("%2e.")
        || segment.eq_ignore_ascii_case("%2e%2e")
    {
        ".."
    } else {
        segment
    }
}

// Resolve dot segments before matching credential scopes, without decoding escaped slashes.
fn normalized_path(path: &str) -> Cow<'_, str> {
    if !path.contains("/.") && !path.contains("/%2") && !path.contains('\\') {
        return Cow::Borrowed(path);
    }
    let mut parts =
        path.strip_prefix('/').unwrap_or(path).rsplit(['/', '\\']).map(path_segment).peekable();
    let directory = matches!(parts.peek(), Some(&"." | &".."));
    let mut parents = 0_usize;
    let mut kept = parts
        .filter(|part| match *part {
            "." => false,
            ".." => {
                parents += 1;
                false
            }
            _ if parents > 0 => {
                parents -= 1;
                false
            }
            _ => true,
        })
        .collect::<Vec<_>>();
    kept.reverse();
    let slash = if directory && !kept.is_empty() { "/" } else { "" };
    Cow::Owned(format!("/{}{slash}", kept.join("/")))
}

fn authority_and_path(url: &str) -> (&str, &str) {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or_default();
    let key = rest.split_once('?').map(|(key, _)| key).unwrap_or(rest);
    key.split_at_checked(key.find('/').unwrap_or(key.len())).unwrap_or_default()
}

/// Holds a validated registry base URL (`https://` or loopback `http://`) without trailing slashes or credentials.
///
/// # Examples
///
/// ```
/// # use sofi_types::{range::ParseError, registry_url::RegistryUrl};
/// # fn main() -> Result<(), ParseError> {
/// let url = RegistryUrl::try_from("https://npm.acme.dev/")?;
/// assert_eq!(url.as_str(), "https://npm.acme.dev");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegistryUrl(Cow<'static, str>);

fn parse_registry_url(text: &str) -> Result<RegistryUrl, ParseError> {
    parse_url(text, Target::Registry).map(|url| RegistryUrl(Cow::Owned(url)))
}

impl_str_newtype!(@parse RegistryUrl, err = ParseError, parse = parse_registry_url, from = &str);

impl RegistryUrl {
    /// The URL without its trailing `/`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{registry_url::RegistryUrl, range::ParseError};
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
    /// # use sofi_types::registry_url::RegistryUrl;
    /// assert_eq!(RegistryUrl::npmjs().as_str(), "https://registry.npmjs.org");
    /// ```
    #[must_use]
    pub const fn npmjs() -> Self {
        Self(Cow::Borrowed("https://registry.npmjs.org"))
    }

    /// `host[:port]`, for messages.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{registry_url::RegistryUrl, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev:8443/p")?.authority(), "npm.acme.dev:8443");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn authority(&self) -> &str {
        authority_and_path(self.as_str()).0
    }

    /// The registry base path without a trailing slash.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{range::ParseError, registry_url::RegistryUrl};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev/npm/")?.path(), "/npm");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn path(&self) -> &str {
        authority_and_path(self.as_str()).1
    }

    /// The `//host/path/` key used to match credentials for this registry.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{registry_url::RegistryUrl, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev/p")?.token_key(), "//npm.acme.dev/p/");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn token_key(&self) -> String {
        let (authority, path) = authority_and_path(self.as_str());
        format!("//{authority}{path}/")
    }

    /// The URL of the packument of `name`; a scoped name goes out as
    /// `@scope%2fname`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{package_name::PackageName, registry_url::RegistryUrl, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let url = RegistryUrl::npmjs().packument_url(&"@lit/task".parse::<PackageName>()?);
    /// assert_eq!(url.as_str(), "https://registry.npmjs.org/@lit%2ftask");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn packument_url(&self, name: &PackageName) -> String {
        match name.as_str().split_once('/') {
            Some((scope, package)) => format!("{self}/{scope}%2f{package}"),
            None => format!("{self}/{name}"),
        }
    }
}

/// Holds a validated tarball URL (`https://` or loopback `http://`) without embedded credentials.
///
/// # Examples
///
/// ```
/// # use sofi_types::{range::ParseError, registry_url::TarballUrl};
/// # fn main() -> Result<(), ParseError> {
/// let url = TarballUrl::try_from("https://npm.acme.dev/lit.tgz")?;
/// assert_eq!(url.authority(), "npm.acme.dev");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TarballUrl(Box<str>);

impl fmt::Debug for TarballUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TarballUrl").field(&RedactedUrl::from(self.as_str())).finish()
    }
}

fn parse_tarball_url(text: &str) -> Result<TarballUrl, ParseError> {
    parse_url(text, Target::Tarball).map(|url| TarballUrl(url.into_boxed_str()))
}

impl_str_newtype!(@parse TarballUrl, err = ParseError, parse = parse_tarball_url, from = &str);

impl TarballUrl {
    /// The `host[:port]` of the URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{registry_url::TarballUrl, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(TarballUrl::try_from("https://npm.acme.dev/lit.tgz")?.authority(), "npm.acme.dev");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn authority(&self) -> &str {
        authority_and_path(self.as_str()).0
    }

    /// The `//host/path` key used to match credentials for this tarball URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{registry_url::TarballUrl, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let url = TarballUrl::try_from("https://npm.acme.dev/p/lit.tgz?x=1")?;
    /// assert_eq!(url.token_key(), "//npm.acme.dev/p/lit.tgz");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn token_key(&self) -> String {
        let (authority, path) = authority_and_path(self.as_str());
        format!("//{authority}{path}")
    }

    /// The URL as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{registry_url::TarballUrl, range::ParseError};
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

#[cfg(test)]
mod tests {
    use core::{
        cmp::Ordering,
        hash::{BuildHasher as _, BuildHasherDefault},
    };
    use std::hash::DefaultHasher;

    use rstest::rstest;

    use crate::{
        package_name::PackageName,
        range::ParseError,
        registry_url::{RedactedUrl, RegistryUrl, TarballUrl},
    };

    #[rstest]
    #[case::ipv6("HTTP://[0:0:0:0:0:0:0:1]:80/npm/", "http://[::1]/npm")]
    #[case::localhost("http://LOCALHOST:04873/", "http://localhost:4873")]
    #[case::hosted(
        "HTTPS://NPM.EXAMPLE:443/org%2Fname/x/%2E././npm///",
        "https://npm.example/org%2Fname/npm"
    )]
    fn normalizes_registry_origins_and_paths(#[case] input: &str, #[case] expected: &str) {
        let url: RegistryUrl = input.parse().unwrap();
        assert_eq!(url.as_str(), expected);
        assert_eq!(url, expected.parse().unwrap());
    }

    #[rstest]
    #[case::localhost("http://LOCALHOST./", "http://localhost")]
    #[case::ipv4("http://127.0.0.1./", "http://127.0.0.1")]
    #[case::dns("https://Npm-1.Example.:443/", "https://npm-1.example")]
    fn normalizes_a_single_dns_root_dot(#[case] input: &str, #[case] origin: &str) {
        assert_eq!(input.parse::<RegistryUrl>().unwrap().as_str(), origin);
        assert_eq!(input.parse::<TarballUrl>().unwrap().as_str(), format!("{origin}/"));
    }

    #[rstest]
    fn restricts_http_to_exact_loopback_hosts(
        #[values("http://localhost.example", "http://127.0.0.2", "http://[::ffff:127.0.0.1]")]
        text: &str,
    ) {
        assert!(matches!(text.parse::<RegistryUrl>(), Err(ParseError::Insecure { .. })));
        assert!(matches!(text.parse::<TarballUrl>(), Err(ParseError::UnsupportedOrigin { .. })));
    }

    #[rstest]
    fn rejects_relative_urls_and_malformed_authorities(
        #[values(
            "//user:secret@host/path",
            "https://:443/path",
            "https://[bad]/",
            "http://[::1].example/",
            "https://evil.com%2f127.0.0.1/pkg",
            "https://ex%61mple.com/pkg",
            "https://foo!bar/pkg",
            "https://example..com/pkg",
            "https://example.com../pkg",
            "https://-npm.example/pkg",
            "https://npm-.example/pkg",
            "https://0177.0.0.1/pkg",
            "https://127.1/pkg",
            "https://0x7f000001/pkg",
            "https://127.0.0.0X1/pkg",
            "https://host:65536/",
            "http://localhost:+80/"
        )]
        text: &str,
    ) {
        let registry = text.parse::<RegistryUrl>().unwrap_err();
        let tarball = text.parse::<TarballUrl>().unwrap_err();
        assert!(matches!(registry, ParseError::Url { .. }));
        assert_eq!(registry, tarball);
        assert!(!format!("{registry:?}").contains("secret"));
    }

    #[rstest]
    fn rejects_fragments_before_the_uri_parser_can_drop_them(
        #[values("https://host/pkg#", "https://host/pkg?signature=secret#secret")] text: &str,
    ) {
        let registry = text.parse::<RegistryUrl>().unwrap_err();
        let tarball = text.parse::<TarballUrl>().unwrap_err();
        assert!(matches!(registry, ParseError::RegistryQueryOrFragment { .. }));
        assert!(matches!(tarball, ParseError::Url { .. }));
        assert!(!format!("{registry:?} {tarball:?}").contains("secret"));
    }

    #[test]
    fn signed_download_uses_the_normalized_path_for_credentials() {
        let url: TarballUrl =
            "https://CDN.Example:443/private/a/../%2e%2E/@pkg/a.tgz?signature=secret%2F+x"
                .parse()
                .unwrap();
        assert_eq!(url.as_str(), "https://cdn.example/@pkg/a.tgz?signature=secret%2F+x");
        assert_eq!(url.token_key(), "//cdn.example/@pkg/a.tgz");
        assert!(!format!("{url:?}").contains("secret"));
    }

    #[rstest]
    #[case::opaque("ci:secret/part@host/p", "host/p")]
    #[case::relative("//user:secret@host:bad/pkg", "//host:bad/pkg")]
    #[case::multiple("https://a:secr@et@host/@scope/pkg?q#f", "https://host/@scope/pkg")]
    #[case::path("https://host/@scope/pkg", "https://host/@scope/pkg")]
    fn redacts_userinfo_without_removing_scoped_paths(#[case] text: &str, #[case] shown: &str) {
        assert_eq!(RedactedUrl::from(text).to_string(), shown);
    }

    #[rstest]
    #[case::https("https://npm.acme.dev/private/", "https://npm.acme.dev/private")]
    #[case::ipv4_loopback("http://127.0.0.1:4873", "http://127.0.0.1:4873")]
    #[case::localhost("http://localhost:4873/", "http://localhost:4873")]
    #[case::ipv6_loopback("http://[::1]:4873", "http://[::1]:4873")]
    fn parses_registry_urls_without_trailing_slash(#[case] text: &str, #[case] kept: &str) {
        let url = RegistryUrl::try_from(text).unwrap();

        assert_eq!(url.as_str(), kept);
    }

    #[rstest]
    #[case::query(
        "https://npm.acme.dev/p?token=secret",
        "registry URL https://npm.acme.dev/p contains a query or fragment"
    )]
    #[case::fragment(
        "https://npm.acme.dev/p#secret",
        "registry URL https://npm.acme.dev/p contains a query or fragment"
    )]
    #[case::npm_http(
        "http://registry.npmjs.org",
        "http://registry.npmjs.org would send the token unencrypted"
    )]
    #[case::insecure(
        "http://registry.acme.dev/",
        "http://registry.acme.dev would send the token unencrypted"
    )]
    #[case::not_https("ftp://acme.dev", "ftp://acme.dev is not an https URL")]
    #[case::no_host("https://", "https:// is not a URL")]
    #[case::credentials(
        "https://me:pw@npm.acme.dev",
        "the URL https://npm.acme.dev carries a user name or password"
    )]
    fn rejects_invalid_registry_urls(#[case] text: &str, #[case] message: &str) {
        let err = RegistryUrl::try_from(text).unwrap_err();

        assert_eq!(err.to_string(), message);
    }

    #[rstest]
    #[case::signed("https://npm.acme.dev/lit.tgz?signature=abc")]
    #[case::plain("https://npm.acme.dev/lit.tgz")]
    #[case::ipv4_loopback("http://127.0.0.1:4873/lit.tgz")]
    #[case::localhost("http://localhost/lit.tgz")]
    #[case::ipv6_loopback("http://[::1]:4873/lit.tgz")]
    fn parses_valid_tarball_urls(#[case] text: &str) {
        let url = TarballUrl::try_from(text).unwrap();

        assert_eq!(url.as_str(), text);
    }

    #[rstest]
    #[case::bad_ipv6_port("http://[::1]:x/lit.tgz", "http://[::1]:x/lit.tgz is not a URL")]
    #[case::remote_http(
        "http://registry.acme.dev/lit.tgz",
        "http://registry.acme.dev/lit.tgz is not an https URL"
    )]
    #[case::loopback_as_user(
        "http://127.0.0.1@acme.dev/lit.tgz",
        "http://acme.dev/lit.tgz is not an https URL"
    )]
    #[case::bad_port("http://127.0.0.1:x/lit.tgz", "http://127.0.0.1:x/lit.tgz is not a URL")]
    #[case::credentials(
        "https://me@npm.acme.dev/lit.tgz",
        "the URL https://npm.acme.dev/lit.tgz carries a user name or password"
    )]
    #[case::file("file:///lit.tgz", "file:///lit.tgz is not an https URL")]
    #[case::credentials_on_http(
        "http://ci:pw@nexus.corp/a.tgz",
        "http://nexus.corp/a.tgz is not an https URL"
    )]
    fn rejects_invalid_tarball_urls(#[case] text: &str, #[case] message: &str) {
        let err = TarballUrl::try_from(text).unwrap_err();

        assert_eq!(err.to_string(), message);
    }

    #[rstest]
    #[case::http("http://ci:TOKEN@nexus.corp/lit.tgz")]
    #[case::ftp("ftp://ci:TOKEN@nexus.corp/lit.tgz")]
    #[case::opaque("ci:TOKEN@nexus.corp/lit.tgz")]
    #[case::https("https://ci:TOKEN@nexus.corp/lit.tgz")]
    fn redacts_passwords_from_url_errors(#[case] text: &str) {
        let shown = [TarballUrl::try_from(text).err(), RegistryUrl::try_from(text).err()]
            .into_iter()
            .flatten()
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("\n");

        assert!(shown.contains("nexus.corp") && !shown.contains("TOKEN"), "{shown}");
    }

    #[rstest]
    #[case::query_and_fragment("http://ci:pw@host:x/?token=pw#pw")]
    #[case::invalid_port("http://ci:pw@host:x/")]
    #[case::invalid_ipv6_port("http://ci:pw@[::1]:x/lit.tgz")]
    fn redacts_credentials_from_unparsable_urls(#[case] text: &str) {
        let shown = RedactedUrl::from(text).to_string();

        assert!(shown.contains("host") || shown.contains("::1"), "{shown}");
        assert!(!shown.contains("pw") && !shown.contains("ci"), "{shown}");
    }

    #[rstest]
    #[case::root("https://registry.npmjs.org/")]
    #[case::normalized("https://REGISTRY.npmjs.org:443/base/..///")]
    fn equates_npmjs_const_and_parsed_origin(#[case] text: &str) {
        const DEFAULT: RegistryUrl = RegistryUrl::npmjs();
        let hasher = BuildHasherDefault::<DefaultHasher>::default();

        let parsed = RegistryUrl::try_from(text).unwrap();

        assert_eq!(DEFAULT, parsed);
        assert_eq!(DEFAULT.cmp(&parsed), Ordering::Equal);
        assert_eq!(hasher.hash_one(DEFAULT), hasher.hash_one(&parsed));
        assert_eq!(hasher.hash_one(DEFAULT), hasher.hash_one(parsed.as_str()));
        assert_eq!(DEFAULT.token_key(), "//registry.npmjs.org/");
        assert!(RegistryUrl::try_from("https://a.example").unwrap() < DEFAULT);
        assert!(DEFAULT < RegistryUrl::try_from("https://registry.npmjs.org.example").unwrap());
    }

    #[rstest]
    #[case::plain(r#""lit""#, "https://registry.npmjs.org/lit")]
    #[case::scoped(r#""@lit/task""#, "https://registry.npmjs.org/@lit%2ftask")]
    fn builds_npmjs_packument_urls(#[case] json: &str, #[case] expected: &str) {
        let name: PackageName = serde_json::from_str(json).unwrap();

        assert_eq!(serde_json::to_string(name.as_str()).unwrap(), json);
        assert_eq!(RegistryUrl::npmjs().packument_url(&name).as_str(), expected);
    }

    #[rstest]
    #[case::root("https://npm.acme.dev/", "lit", "https://npm.acme.dev/lit")]
    #[case::scoped(
        "https://npm.acme.dev:8443/team%2Fone/npm///",
        "@acme/ui",
        "https://npm.acme.dev:8443/team%2Fone/npm/@acme%2fui"
    )]
    fn preserves_base_path_on_packument_urls(
        #[case] base: &str,
        #[case] name: &str,
        #[case] expected: &str,
    ) {
        let registry = RegistryUrl::try_from(base).unwrap();
        let pkg: PackageName = name.parse().unwrap();

        assert_eq!(registry.packument_url(&pkg).as_str(), expected);
    }

    #[test]
    fn formats_registry_authority_and_token_key() {
        let url = RegistryUrl::try_from("https://npm.acme.dev:8443/private/").unwrap();

        assert_eq!(url.authority(), "npm.acme.dev:8443");
        assert_eq!(url.token_key(), "//npm.acme.dev:8443/private/");
        assert_eq!(RegistryUrl::npmjs().authority(), "registry.npmjs.org");
    }
}
