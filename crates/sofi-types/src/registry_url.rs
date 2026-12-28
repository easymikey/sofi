//! Registry and tarball URLs, checked once when parsed.

use core::{
    cmp::Ordering,
    hash::{Hash, Hasher},
    net::{Ipv4Addr, Ipv6Addr},
};

use data_encoding::BASE64;
use url::{Host, Url};

use crate::{package_name::PackageName, range::ParseError};

/// Basic-auth payload of `user:pass`; an already-encoded value is only trimmed.
#[must_use]
pub fn encode_basic_auth(auth: &str) -> String {
    let auth = auth.trim();
    if auth.contains(':') { BASE64.encode(auth.as_bytes()) } else { auth.to_owned() }
}

/// Basic-auth payload from a user and a base64 `_password`; `None` when it is not base64.
#[must_use]
pub fn encode_basic_password(user: &str, pass_b64: &str) -> Option<String> {
    let pass = BASE64.decode(pass_b64.trim().as_bytes()).ok()?;
    let raw: Vec<u8> = user.bytes().chain(*b":").chain(pass).collect();
    Some(BASE64.encode(&raw))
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
        Self(match Url::parse(text) {
            Ok(url) => redact_credentials(url, text),
            Err(_) => without_userinfo(text),
        })
    }
}

fn without_userinfo(text: &str) -> String {
    let authority_and_path =
        text.split_once("://").map(|(_, rest)| rest).unwrap_or(text).trim_start_matches('/');
    let authority = authority_and_path.split('/').next().unwrap_or(authority_and_path);
    let userinfo_len =
        authority.rsplit_once('@').map(|(userinfo, _)| userinfo.len() + 1).unwrap_or(0);
    format!(
        "{}{}",
        text.strip_suffix(authority_and_path).unwrap_or_default(),
        authority_and_path.split_at_checked(userinfo_len).map(|(_, rest)| rest).unwrap_or_default()
    )
}

fn redact_credentials(mut url: Url, text: &str) -> String {
    // A path like `ci:TOKEN@host/x` has no authority, so the user is cut from the path.
    let redacted_opaque_path = match url.path().rsplit_once('@') {
        Some((_, path)) if url.cannot_be_a_base() => Some(path.to_owned()),
        _ => None,
    };
    if url.username().is_empty() && url.password().is_none() && redacted_opaque_path.is_none() {
        return text.to_owned();
    }
    if let Some(path) = redacted_opaque_path {
        url.set_path(&path);
    }
    // Both refuse only a URL without a host, which has no authority to clean.
    url.set_username("").unwrap_or_default();
    url.set_password(None).unwrap_or_default();
    let redacted = url.as_str();
    (if text.ends_with('/') { redacted } else { redacted.trim_end_matches('/') }).to_owned()
}

impl_str_newtype!(RedactedUrl, doc = "Returns the redacted URL text.");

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
#[derive(Debug, Clone)]
pub struct RegistryUrl(Inner);

#[derive(Debug, Clone)]
enum Inner {
    NpmJs,
    Custom(Box<Url>),
}

impl Eq for RegistryUrl {}

impl PartialEq for RegistryUrl {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Ord for RegistryUrl {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl PartialOrd for RegistryUrl {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Hash for RegistryUrl {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

// `http://` is permitted only on loopback so credentials and integrity digests never travel in plaintext.
fn is_localhost(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip == Ipv6Addr::LOCALHOST,
        None => false,
    }
}

impl TryFrom<Url> for RegistryUrl {
    type Error = ParseError;

    fn try_from(mut url: Url) -> Result<Self, ParseError> {
        let redacted_url = || RedactedUrl::from(url.as_str().trim_end_matches('/'));
        (url.host().is_some() && matches!(url.scheme(), "https" | "http"))
            .then_some(())
            .ok_or_else(|| ParseError::UnsupportedOrigin { url: redacted_url() })?;
        (url.username().is_empty() && url.password().is_none())
            .then_some(())
            .ok_or_else(|| ParseError::Credentials { url: redacted_url() })?;
        (url.scheme() == "https" || is_localhost(&url))
            .then_some(())
            .ok_or_else(|| ParseError::Insecure { url: redacted_url() })?;
        (url.query().is_none() && url.fragment().is_none())
            .then_some(())
            .ok_or_else(|| ParseError::RegistryQueryOrFragment { url: redacted_url() })?;
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&path);
        Ok(Self(Inner::Custom(Box::new(url))))
    }
}

fn parse_registry_url(text: &str) -> Result<RegistryUrl, ParseError> {
    Url::parse(text)
        .map_err(|reason| ParseError::Url { url: RedactedUrl::from(text), reason })?
        .try_into()
}

impl_str_newtype!(@str_traits RegistryUrl);
impl_str_newtype!(@parse_traits RegistryUrl, err = ParseError, parse = parse_registry_url);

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
        match &self.0 {
            Inner::NpmJs => "https://registry.npmjs.org",
            Inner::Custom(url) => url.as_str().trim_end_matches('/'),
        }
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
        Self(Inner::NpmJs)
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
        match &self.0 {
            Inner::NpmJs => "registry.npmjs.org",
            Inner::Custom(url) => url.authority(),
        }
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
        match &self.0 {
            Inner::NpmJs => "",
            Inner::Custom(url) => url.path().trim_end_matches('/'),
        }
    }

    /// The `//host/path/` key under which `.npmrc` keeps the token.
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
        format!("//{}{}/", self.authority(), self.path())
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
    pub fn packument_url(&self, name: &PackageName) -> Url {
        let mut url = match &self.0 {
            Inner::NpmJs => name.npm_origin().clone(),
            Inner::Custom(url) => Url::clone(url),
        };
        let base = self.path();
        // PathSegmentsMut::push writes %2F, but packument URLs use lowercase %2f.
        let packument_path = match name.as_str().split_once('/') {
            Some((scope, package)) => format!("{base}/{scope}%2f{package}"),
            None => format!("{base}/{name}"),
        };
        url.set_path(&packument_path);
        url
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TarballUrl(Box<Url>);

impl TryFrom<Url> for TarballUrl {
    type Error = ParseError;

    fn try_from(url: Url) -> Result<Self, ParseError> {
        let allowed_origin = url.host().is_some()
            && (url.scheme() == "https" || (url.scheme() == "http" && is_localhost(&url)));
        allowed_origin.then_some(()).ok_or_else(|| ParseError::UnsupportedOrigin {
            url: RedactedUrl::from(url.as_str()),
        })?;
        (url.username().is_empty() && url.password().is_none())
            .then_some(())
            .ok_or_else(|| ParseError::Credentials { url: RedactedUrl::from(url.as_str()) })?;
        Ok(Self(Box::new(url)))
    }
}

fn parse_tarball_url(text: &str) -> Result<TarballUrl, ParseError> {
    Url::parse(text)
        .map_err(|reason| ParseError::Url { url: RedactedUrl::from(text), reason })?
        .try_into()
}

impl_str_newtype!(@str_traits TarballUrl);
impl_str_newtype!(@parse_traits TarballUrl, err = ParseError, parse = parse_tarball_url);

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
        self.0.authority()
    }

    /// The `//host/path` key the `.npmrc` token for this URL is looked up by.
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
        format!("//{}{}", self.0.authority(), self.0.path())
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
        self.0.as_str()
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
        registry_url::{RedactedUrl, RegistryUrl, TarballUrl},
    };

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

        assert_eq!(serde_json::to_string(&name).unwrap(), json);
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
