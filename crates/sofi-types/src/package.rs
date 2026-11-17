//! The names, ranges, digests and URLs of the dependency code, each checked
//! once when parsed, so no function re-checks a string.

use core::{
    borrow::Borrow,
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
    str::FromStr,
};
use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use url::{Host, Url};

mod json;

pub use json::{NotPackageJson, PackageJson};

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
    /// The text has no sha256, sha384 or sha512 digest.
    #[error("{text} has no sha256, sha384 or sha512 digest")]
    Integrity {
        /// The refused text.
        text: String,
    },
    /// The text is not a URL.
    #[error("{url} is not a URL")]
    Url {
        /// The refused text, without the credential.
        url: Anonymous,
        /// What is wrong with it.
        #[source]
        reason: url::ParseError,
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
    /// # use sofi_types::package::{PackageName, ParseError};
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
    /// # use sofi_types::package::{PackageName, ParseError};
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
/// # use sofi_types::package::{PackageId, PackageName, Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let id = PackageId { name: "lit".parse::<PackageName>()?, version: Version::parse("3.1.0")? };
/// assert_eq!(id.to_string(), "lit@3.1.0");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PackageId {
    /// The package.
    pub name: PackageName,
    /// The release.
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

/// An npm range as written (`^2`) and parsed; Display gives the text, as
/// error messages need.
#[derive(Debug, Clone)]
pub struct Range {
    value: nodejs_semver::Range,
    repr: Box<str>,
}

impl FromStr for Range {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        nodejs_semver::Range::parse(text)
            .map(|value| Self { value, repr: text.into() })
            .map_err(|_| ParseError::Range { text: text.to_owned() })
    }
}

impl Range {
    /// Whether `version` satisfies the range.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{Range, ParseError, Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let range = "^2".parse::<Range>()?;
    /// assert!(range.allows(&"2.1.0".parse::<Version>()?));
    /// assert!(!range.allows(&"3.0.0".parse::<Version>()?));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn allows(&self, version: &Version) -> bool {
        version.satisfies(&self.value)
    }

    /// The range as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{Range, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!("^2".parse::<Range>()?.as_str(), "^2");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.repr
    }
}

// By text: two spellings of one range stay two asks in a conflict message.
impl PartialEq for Range {
    fn eq(&self, other: &Self) -> bool {
        self.repr == other.repr
    }
}

impl Eq for Range {}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.repr)
    }
}

/// A hash algorithm of an SRI string, the weakest first so the strongest is the
/// greatest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Algorithm {
    Sha256,
    Sha384,
    Sha512,
}

impl Algorithm {
    fn named(name: &str) -> Option<Self> {
        match name {
            "sha256" => Some(Self::Sha256),
            "sha384" => Some(Self::Sha384),
            "sha512" => Some(Self::Sha512),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
        }
    }
}

/// The strongest sha256, sha384 or sha512 hash of an SRI string; weaker
/// algorithms, such as sha1, are ignored.
///
/// # Examples
///
/// ```
/// # use sofi_types::package::{Integrity, ParseError};
/// # fn main() -> Result<(), ParseError> {
/// let integrity = "sha1-AQID sha512-AQID?opt".parse::<Integrity>()?;
/// assert_eq!(integrity.to_string(), "sha512-AQID");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct Integrity {
    algorithm: Algorithm,
    digest: Box<[u8]>,
}

impl TryFrom<String> for Integrity {
    type Error = ParseError;

    fn try_from(text: String) -> Result<Self, ParseError> {
        text.parse()
    }
}

impl FromStr for Integrity {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        text.split_whitespace()
            .filter_map(Self::hash)
            .max()
            .ok_or_else(|| ParseError::Integrity { text: text.to_owned() })
    }
}

impl fmt::Display for Integrity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.algorithm.name(), STANDARD.encode(&self.digest))
    }
}

impl Integrity {
    /// The hash of one SRI token, `<algorithm>-<base64>` with optional `?options`.
    fn hash(token: &str) -> Option<Self> {
        let (name, base64) = token.split('?').next()?.split_once('-')?;
        let digest = STANDARD.decode(base64).ok().filter(|bytes| !bytes.is_empty())?;
        Some(Self { algorithm: Algorithm::named(name)?, digest: digest.into() })
    }

    /// Where a store keeps the package of this hash: the algorithm, then the
    /// digest in lowercase hex, which has no `/` or `+`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{Integrity, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let path = "sha512-AQID".parse::<Integrity>()?.cache_path();
    /// assert_eq!(path, std::path::Path::new("sha512").join("010203"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn cache_path(&self) -> PathBuf {
        let hex = (self.digest.iter())
            .flat_map(|byte| [byte >> 4, byte & 15])
            .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
            .collect::<String>();
        PathBuf::from(self.algorithm.name()).join(hex)
    }
}

/// One `[pins]` entry of the config file: the exact version of a package of
/// the resolved tree and the digest its tarball must have.
///
/// # Examples
///
/// ```
/// # use sofi_types::package::{Integrity, Pin, ParseError, Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eA==".parse::<Integrity>()? };
/// assert_eq!(pin.version.to_string(), "1.2.0");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// The exact version.
    pub version: Version,
    /// The `sha512-<base64>` of the tarball.
    pub integrity: Integrity,
}

/// The packages a package asks for, by name, each with the range it asks for.
///
/// npm lets a value be `workspace:*`, `file:..`, a git URL or `latest`, which
/// [`Range`] refuses: such an entry is kept as the error with its text, so one
/// odd entry never refuses the whole file.
///
/// # Examples
///
/// ```
/// # use sofi_types::package::{Dependencies, PackageName};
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
        let written: alloc::collections::BTreeMap<PackageName, String> =
            serde::Deserialize::deserialize(deserializer)?;
        Ok(written.into_iter().map(|(name, text)| (name, text.parse())).collect())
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

/// The pin of each package, by name.
///
/// # Examples
///
/// ```
/// # use sofi_types::package::Pins;
/// assert_eq!(Pins::default().iter().count(), 0);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(transparent)]
pub struct Pins(alloc::collections::BTreeMap<PackageName, Pin>);

impl FromIterator<(PackageName, Pin)> for Pins {
    fn from_iter<I: IntoIterator<Item = (PackageName, Pin)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl IntoIterator for Pins {
    type Item = (PackageName, Pin);
    type IntoIter = alloc::collections::btree_map::IntoIter<PackageName, Pin>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl Pins {
    /// The version of each pin, the preferences a resolution starts from.
    #[must_use]
    pub fn versions(&self) -> alloc::collections::BTreeMap<PackageName, Version> {
        self.0.iter().map(|(name, pin)| (name.clone(), pin.version.clone())).collect()
    }

    /// The pin of the package `name`.
    #[must_use]
    pub fn get<Q: Ord + ?Sized>(&self, name: &Q) -> Option<&Pin>
    where
        PackageName: Borrow<Q>,
    {
        self.0.get(name)
    }

    /// The name and pin of the package `name`.
    #[must_use]
    pub fn get_key_value<Q: Ord + ?Sized>(&self, name: &Q) -> Option<(&PackageName, &Pin)>
    where
        PackageName: Borrow<Q>,
    {
        self.0.get_key_value(name)
    }

    /// Whether no package is pinned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every pin, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&PackageName, &Pin)> {
        self.0.iter()
    }

    /// What became of each pin from `self` to `new`, by name; a pin that did
    /// not change yields nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{Integrity, Pin, Pins, PackageName, Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eA==".parse::<Integrity>()? };
    /// let old: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// assert_eq!(old.diff(&old).count(), 0);
    /// assert_eq!(old.diff(&Pins::default()).count(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub fn diff<'a>(&'a self, new: &'a Self) -> impl Iterator<Item = PinDiff> + 'a {
        let names: alloc::collections::BTreeSet<&PackageName> =
            self.0.keys().chain(new.0.keys()).collect();
        names.into_iter().filter_map(|name| PinDiff::of(name, self.0.get(name), new.0.get(name)))
    }
}

/// What became of one pin between two sets of [`Pins`]; its `Display` is the
/// line users see.
///
/// # Examples
///
/// ```
/// # use sofi_types::package::{Integrity, Pin, Pins, PackageName, Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eA==".parse::<Integrity>()? };
/// let new: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
/// let lines: Vec<String> = Pins::default().diff(&new).map(|change| change.to_string()).collect();
/// assert_eq!(lines, ["+ lit 1.2.0"]);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinDiff {
    /// A pin the new set has and the old lacks.
    Added(PackageName, Pin),
    /// A pin the old set has and the new lacks.
    Removed(PackageName, Pin),
    /// The package is pinned at another version.
    Updated {
        /// The package.
        name: PackageName,
        /// The old pin.
        from: Pin,
        /// The new pin.
        to: Pin,
    },
    /// The package is pinned at the same version with another integrity.
    Repacked {
        /// The package.
        name: PackageName,
        /// The old pin.
        from: Pin,
        /// The new pin.
        to: Pin,
    },
}

impl PinDiff {
    /// The change of `name` from the pin `old` to the pin `new`, if any.
    fn of(name: &PackageName, old: Option<&Pin>, new: Option<&Pin>) -> Option<Self> {
        use PinDiff::{Added, Removed, Repacked, Updated};
        let name = name.clone();
        match (old.cloned(), new.cloned()) {
            (None, Some(to)) => Some(Added(name, to)),
            (Some(from), None) => Some(Removed(name, from)),
            (Some(f), Some(t)) if f.version != t.version => Some(Updated { name, from: f, to: t }),
            (Some(f), Some(t)) if f != t => Some(Repacked { name, from: f, to: t }),
            _ => None,
        }
    }

    /// The package and its old and new pin, when this is a version change.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{Integrity, Pin, Pins, PackageName, Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eA==".parse::<Integrity>()? };
    /// let new: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// let added = Pins::default().diff(&new).next().ok_or("no change")?;
    /// assert_eq!(added.updated(), None);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn updated(&self) -> Option<(&PackageName, &Pin, &Pin)> {
        match self {
            Self::Updated { name, from, to } => Some((name, from, to)),
            Self::Added(..) | Self::Removed(..) | Self::Repacked { .. } => None,
        }
    }

    /// Whether the pin is gone.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{Integrity, Pin, Pins, PackageName, Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eA==".parse::<Integrity>()? };
    /// let old: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// let removed = old.diff(&Pins::default()).next().ok_or("no change")?;
    /// assert!(removed.is_removed());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_removed(&self) -> bool {
        matches!(self, Self::Removed(..))
    }
}

/// What is said of a repacked pin, after its name and version.
const REPACKED: &str = "tarball changed; its new integrity is pinned";

impl fmt::Display for PinDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use PinDiff::{Added, Removed, Repacked, Updated};
        match self {
            Added(name, pin) => write!(f, "+ {name} {}", pin.version),
            Removed(name, pin) => write!(f, "- {name} {}", pin.version),
            Updated { name, from, to } => write!(f, "~ {name} {} -> {}", from.version, to.version),
            Repacked { name, to, .. } => write!(f, "! {name}@{} {REPACKED}", to.version),
        }
    }
}

/// A registry: https, or http to this machine; no user name or password. The
/// path has no trailing `/`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RegistryUrl(Box<Url>);

/// `http://` only to this machine, since the token and the packument (with
/// the integrity that gets pinned) would travel unencrypted.
impl TryFrom<Url> for RegistryUrl {
    type Error = ParseError;

    fn try_from(mut url: Url) -> Result<Self, ParseError> {
        let shown = || Anonymous::from(url.as_str().trim_end_matches('/'));
        let local = match url.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
            Some(Host::Ipv6(ip)) => ip == Ipv6Addr::LOCALHOST,
            None => false,
        };
        (url.host().is_some() && matches!(url.scheme(), "https" | "http"))
            .then_some(())
            .ok_or_else(|| ParseError::NotHttps { url: shown() })?;
        (url.username().is_empty() && url.password().is_none())
            .then_some(())
            .ok_or_else(|| ParseError::Credentials { url: shown() })?;
        (url.scheme() == "https" || local)
            .then_some(())
            .ok_or_else(|| ParseError::Insecure { url: shown() })?;
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&path);
        Ok(Self(Box::new(url)))
    }
}

impl TryFrom<&str> for RegistryUrl {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        Url::parse(text)
            .map_err(|reason| ParseError::Url { url: Anonymous::from(text), reason })?
            .try_into()
    }
}

impl RegistryUrl {
    /// The URL without its trailing `/`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev/")?.as_str(), "https://npm.acme.dev");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str().trim_end_matches('/')
    }

    /// The public npm registry.
    ///
    /// # Panics
    ///
    /// Never: the text is a constant that parses.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::RegistryUrl;
    /// assert_eq!(RegistryUrl::npmjs().as_str(), "https://registry.npmjs.org");
    /// ```
    #[must_use]
    #[expect(clippy::expect_used, reason = "the text is a constant that parses")]
    pub fn npmjs() -> Self {
        Self(Box::new(Url::parse("https://registry.npmjs.org").expect("a constant URL")))
    }

    /// `host[:port]`, for messages.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev:8443/p")?.host(), "npm.acme.dev:8443");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn host(&self) -> &str {
        self.0.authority()
    }

    /// The `//host/path/` key under which `.npmrc` keeps the token.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(RegistryUrl::try_from("https://npm.acme.dev/p")?.token_key(), "//npm.acme.dev/p/");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn token_key(&self) -> String {
        format!("//{}{}/", self.0.authority(), self.0.path().trim_end_matches('/'))
    }

    /// The URL of the packument of `name`; a scoped name goes out as
    /// `@scope%2fname`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{PackageName, RegistryUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let url = RegistryUrl::npmjs().packument(&"@lit/task".parse::<PackageName>()?);
    /// assert_eq!(url.as_str(), "https://registry.npmjs.org/@lit%2ftask");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn packument(&self, name: &PackageName) -> Url {
        let mut url = Url::clone(&self.0); // mut: Url changes its path only through &mut
        let base = self.0.path().trim_end_matches('/');
        url.set_path(&format!("{base}/{}", name.as_str().replace('/', "%2f")));
        url
    }
}

/// A tarball: https, or http to this machine (a test registry); no user name
/// or password.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TarballUrl(Box<Url>);

impl TryFrom<Url> for TarballUrl {
    type Error = ParseError;

    fn try_from(url: Url) -> Result<Self, ParseError> {
        let local = match url.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
            Some(Host::Ipv6(ip)) => ip == Ipv6Addr::LOCALHOST,
            None => false,
        };
        let reachable =
            url.host().is_some() && (url.scheme() == "https" || (url.scheme() == "http" && local));
        reachable
            .then_some(())
            .ok_or_else(|| ParseError::NotHttps { url: Anonymous::from(url.as_str()) })?;
        (url.username().is_empty() && url.password().is_none())
            .then_some(())
            .ok_or_else(|| ParseError::Credentials { url: Anonymous::from(url.as_str()) })?;
        Ok(Self(Box::new(url)))
    }
}

impl TryFrom<&str> for TarballUrl {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        Url::parse(text)
            .map_err(|reason| ParseError::Url { url: Anonymous::from(text), reason })?
            .try_into()
    }
}

impl TarballUrl {
    /// The `host[:port]` of the URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{TarballUrl, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!(TarballUrl::try_from("https://npm.acme.dev/lit.tgz")?.host(), "npm.acme.dev");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn host(&self) -> &str {
        self.0.authority()
    }

    /// The URL as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::package::{TarballUrl, ParseError};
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

/// The `host[:port]` (with any user name) at the start of `rest`.
fn authority(rest: &str) -> &str {
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn pin(version: &str, integrity: &str) -> Pin {
        Pin { version: Version::parse(version).unwrap(), integrity: integrity.parse().unwrap() }
    }

    fn pins(entries: &[(&str, &str, &str)]) -> Pins {
        entries
            .iter()
            .map(|(name, version, integrity)| (name.parse().unwrap(), pin(version, integrity)))
            .collect()
    }

    #[rstest]
    #[case("lit", true)]
    #[case("@lit/task", true)]
    #[case("JSONStream", true)]
    #[case("lodash.merge", true)]
    #[case("@a/b-c_d~e", true)]
    #[case("", false)]
    #[case("Bad Name", false)]
    #[case(".x", false)]
    #[case("_x", false)]
    #[case("@/x", false)]
    #[case("@a/", false)]
    #[case("a/b", false)]
    #[case("@a/b/c", false)]
    #[case("ü", false)]
    fn package_names_follow_npm_rules(#[case] text: &str, #[case] good: bool) {
        assert_eq!(text.parse::<PackageName>().is_ok(), good, "{text}");
    }

    #[test]
    fn a_package_name_is_at_most_214_characters() {
        assert_eq!("a".repeat(214).parse::<PackageName>().map(|name| name.as_str().len()), Ok(214));
        assert_eq!(
            "a".repeat(215).parse::<PackageName>(),
            Err(ParseError::PackageName { text: "a".repeat(215) })
        );
    }

    #[test]
    fn two_sets_of_pins_tell_what_was_added_removed_updated_and_repacked() {
        let old = pins(&[
            ("a", "1.0.0", "sha512-YQ=="),
            ("b", "1.0.0", "sha512-Yg=="),
            ("c", "1.0.0", "sha512-Yw=="),
            ("d", "1.0.0", "sha512-ZA=="),
            ("e", "1.0.0", "sha512-ZQ=="),
        ]);
        let new = pins(&[
            ("b", "1.0.0", "sha512-Yg=="),
            ("c", "2.0.0", "sha512-YzI="),
            ("d", "1.0.0", "sha512-ZDI="),
            ("e", "1.0.0", "sha512-ZQ=="),
            ("f", "3.0.0", "sha512-Zg=="),
        ]);
        let lines: Vec<String> = old.diff(&new).map(|change| change.to_string()).collect();
        assert_eq!(
            lines,
            [
                "- a 1.0.0",
                "~ c 1.0.0 -> 2.0.0",
                "! d@1.0.0 tarball changed; its new integrity is pinned",
                "+ f 3.0.0",
            ]
        );
    }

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
        assert_eq!(text.parse::<PackageName>().is_ok(), valid);
    }

    #[rstest]
    #[case("@lit/reactive-element", Some("@lit"))]
    #[case("lit", None)]
    fn only_a_scoped_name_has_a_scope(#[case] text: &str, #[case] scope: Option<&str>) {
        assert_eq!(text.parse::<PackageName>().unwrap().scope(), scope);
    }

    #[rstest]
    #[case("^2", true)]
    #[case(">=1 <3 || 4.x", true)]
    #[case("*", true)]
    #[case("banana", false)]
    fn a_range_is_what_npm_reads(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(text.parse::<Range>().is_ok(), valid);
    }

    #[rstest]
    #[case("sha512-YWJj", true)]
    #[case("sha1-eA== sha512-YWJj", true)]
    #[case("sha256-YWJj", true)]
    #[case("sha1-YWJj", false)]
    #[case("sha512-", false)]
    #[case("sha512-x", false)]
    #[case("", false)]
    fn an_integrity_needs_a_sha256_or_stronger_digest(#[case] text: &str, #[case] valid: bool) {
        assert_eq!(text.parse::<Integrity>().is_ok(), valid);
    }

    #[test]
    fn an_integrity_keeps_the_strongest_hash() {
        let integrity =
            "sha1-eA== sha256-YWJj sha512-YWJk?opt sha384-YWJl".parse::<Integrity>().unwrap();
        assert_eq!(integrity.to_string(), "sha512-YWJk");
        assert_eq!(integrity, "sha512-YWJk".parse::<Integrity>().unwrap());
    }

    #[test]
    fn a_cache_path_is_the_algorithm_and_the_hex_of_the_digest() {
        // sha512 of "abc", as hex and as base64.
        let hex = "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
                   2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";
        let sri = "sha512-3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==";
        assert_eq!(
            sri.parse::<Integrity>().unwrap().cache_path(),
            std::path::Path::new("sha512").join(hex)
        );
    }

    #[rstest]
    #[case("https://npm.acme.dev/private/", "https://npm.acme.dev/private")]
    #[case("http://127.0.0.1:4873", "http://127.0.0.1:4873")]
    #[case("http://localhost:4873/", "http://localhost:4873")]
    #[case("http://[::1]:4873", "http://[::1]:4873")]
    fn a_registry_url_is_https_or_local_http_without_a_trailing_slash(
        #[case] text: &str,
        #[case] kept: &str,
    ) {
        assert_eq!(RegistryUrl::try_from(text).unwrap().as_str(), kept);
    }

    #[rstest]
    #[case("http://registry.acme.dev/", ParseError::Insecure { url: "http://registry.acme.dev".into() })]
    #[case("ftp://acme.dev", ParseError::NotHttps { url: "ftp://acme.dev".into() })]
    #[case("https://", ParseError::Url { url: "https://".into(), reason: url::ParseError::EmptyHost })]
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
    #[case("a/b".parse::<PackageName>().err(), "a/b is not a package name")]
    #[case("banana".parse::<Range>().err(), "banana is not an npm range")]
    #[case("sha1-eA==".parse::<Integrity>().err(), "sha1-eA== has no sha256, sha384 or sha512 digest")]
    #[case(RegistryUrl::try_from("ftp://ci:pw@acme.dev").err(), "ftp://acme.dev is not an https URL")]
    #[case(TarballUrl::try_from("http://ci:pw@nexus.corp/a.tgz").err(), "http://nexus.corp/a.tgz is not an https URL")]
    #[case(RegistryUrl::try_from("http://acme.dev/").err(), "http://acme.dev would send the token unencrypted")]
    #[case(RegistryUrl::try_from("https://me:pw@acme.dev").err(), "the URL https://acme.dev carries a user name or password")]
    fn a_parse_error_names_what_was_refused(#[case] error: Option<ParseError>, #[case] text: &str) {
        assert_eq!(error.map(|error| error.to_string()).as_deref(), Some(text));
    }

    #[test]
    fn a_registry_url_names_its_host_key_and_packuments() {
        let url = RegistryUrl::try_from("https://npm.acme.dev:8443/private/").unwrap();
        assert_eq!(url.host(), "npm.acme.dev:8443");
        assert_eq!(url.token_key(), "//npm.acme.dev:8443/private/");
        assert_eq!(
            url.packument(&"@acme/ui".parse::<PackageName>().unwrap()).as_str(),
            "https://npm.acme.dev:8443/private/@acme%2fui"
        );
        assert_eq!(RegistryUrl::npmjs().host(), "registry.npmjs.org");
    }
}
