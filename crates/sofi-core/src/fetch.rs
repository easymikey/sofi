//! Fetching: what a value wants in the cache, what the world unpacked, and
//! how asking a registry fails.

use std::path::PathBuf;

use crate::{
    exchange::Registry,
    file::Cause,
    integrity::Integrity,
    package_name::{PackageId, PackageName},
    pin::PinDiff,
    registry_url::RegistryUrl,
};

/// Why the HTTP client rejected a registry certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CertificateError {
    /// The issuer is not trusted.
    #[error("certificate has an unknown issuer")]
    UnknownIssuer,
    /// The certificate did not pass verification.
    #[error("certificate was rejected")]
    Rejected,
}

/// Why a registry did not hand something over.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum RegistryError {
    /// The registry could not be reached.
    #[error("{} did not answer for {name}", registry.as_str())]
    #[diagnostic(help("check the network and run again"))]
    NoAnswer {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
        /// What the world said.
        #[source]
        cause: Cause,
    },
    /// A TLS certificate could not be verified.
    #[error("TLS {reason} while fetching {name} via {}", registry.authority())]
    #[diagnostic(help(
        "check the certificate chain; for a corporate registry, check your organization's CA in the system certificate store"
    ))]
    Certificate {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
        /// Why the certificate could not be verified.
        reason: CertificateError,
    },
    /// The registry has no package of that name.
    #[error("package {name} was not found on {}", registry.authority())]
    NotFound {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The registry has no package of that name, which is scoped and has no
    /// `.npmrc` line routing its scope: a private registry may serve it.
    #[error("package {name} was not found on {}", registry.authority())]
    #[diagnostic(help("if {0} is private, add the line {0}:registry=<URL> to .npmrc", name.scope().unwrap_or_default()))]
    NotFoundUnrouted {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The responding server refused access to the package.
    #[error("{authority} returned HTTP {status} for {name}")]
    Unauthorized {
        /// The package asked for.
        name: PackageName,
        /// The host and optional port of the final response.
        authority: Box<str>,
        /// The HTTP response status.
        status: u16,
        /// Guidance based on the credentials sent with this request.
        #[help]
        help: Box<str>,
    },
    /// The registry sent a packument that is not one.
    #[error("the packument of {name} from {} is not valid", registry.authority())]
    #[diagnostic(help("a proxy or a login page may answer in place of the registry"))]
    NotPackument {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The registry supplies only a legacy shasum for the pinned release.
    #[error(transparent)]
    #[diagnostic(transparent)]
    LegacyShasum(#[from] crate::registry::LegacyShasum),
    /// The packument does not list the release.
    #[error("{} lists no version {} of {}", registry.authority(), id.version, id.name)]
    #[diagnostic(help("the release may be unpublished: pin another one with sofi update"))]
    NoVersion {
        /// The package release asked for.
        id: PackageId,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The tarball is not the one the digest names.
    #[error("the tarball does not match its pinned integrity")]
    Mismatch,
    /// The tarball is not a readable archive.
    #[error("the tarball of {name} is not a readable archive")]
    #[diagnostic(help("run again; if it stays, the registry serves a damaged file"))]
    Archive {
        /// The package asked for.
        name: PackageName,
        /// What the world said.
        #[source]
        cause: Cause,
    },
}

/// Why a package did not get into the cache.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The tarball could not be downloaded.
    #[error("cannot download {id}")]
    Download {
        /// The package release.
        id: PackageId,
        /// Why the registry did not hand it over.
        #[source]
        #[diagnostic_source]
        source: RegistryError,
    },
    /// The cache could not take the unpacked package.
    #[error("cannot write {}", path.display())]
    #[diagnostic(help("check that the cache directory is writable and the disk has room"))]
    Store {
        /// Where the package belongs in the cache.
        path: PathBuf,
        /// What the world said.
        #[source]
        cause: Cause,
    },
    /// There is no cache directory to put the package in.
    #[error("there is no cache directory")]
    #[diagnostic(help("set XDG_CACHE_HOME or HOME"))]
    NoCache,
    /// The tarball is not the one pinned.
    #[error("the registry changed the tarball of {0}")]
    #[diagnostic(help("check it, then run again with --accept-tarball-change"))]
    Changed(PackageId),
}

/// What to do when a pinned version's tarball is no longer the one pinned.
///
/// # Examples
///
/// ```
/// # use sofi_core::fetch::TarballChangePolicy;
/// assert_eq!(TarballChangePolicy::from(true), TarballChangePolicy::Accept);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum TarballChangePolicy {
    /// Fail with [`Error::Changed`].
    #[default]
    Refuse,
    /// Take the new tarball.
    Accept,
}

/// The flag `--accept-tarball-change`, as clap sets it.
impl From<bool> for TarballChangePolicy {
    fn from(accept: bool) -> Self {
        // A one-field tuple: `match accept { true => .. }` is `match_bool`, `if` is a nested block.
        match (accept,) {
            (true,) => Self::Accept,
            (false,) => Self::Refuse,
        }
    }
}

impl TarballChangePolicy {
    /// `diff`, unless it is a repacked pin that this choice refuses.
    ///
    /// # Errors
    ///
    /// [`Error::Changed`] for a repacked pin when `self` is [`TarballChangePolicy::Refuse`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{fetch::TarballChangePolicy, integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pin = |integrity: &str| -> Result<Pin, Box<dyn core::error::Error>> {
    ///     Ok(Pin { version: Version::parse("1.2.0")?, integrity: integrity.parse::<Integrity>()? })
    /// };
    /// let name = "lit".parse::<PackageName>()?;
    /// let old: Pins = [(name.clone(), pin("sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==")?)].into_iter().collect();
    /// let new: Pins = [(name, pin("sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==")?)].into_iter().collect();
    /// let change = old.diff(&new).next().ok_or("no change")?;
    /// assert!(TarballChangePolicy::Refuse.allow(change.clone()).is_err());
    /// assert_eq!(TarballChangePolicy::Accept.allow(change.clone())?, change);
    /// # Ok(())
    /// # }
    /// ```
    pub fn allow(self, diff: PinDiff) -> Result<PinDiff, Error> {
        let repacked = match &diff {
            PinDiff::Repacked { name, to, .. } => Some(PackageId::from((name, to))),
            PinDiff::Added(..) | PinDiff::Removed(..) | PinDiff::Updated { .. } => None,
        };
        match (repacked, self) {
            (Some(id), Self::Refuse) => Err(Error::Changed(id)),
            (Some(_), Self::Accept) | (None, _) => Ok(diff),
        }
    }
}

/// One package to put into the cache, with the registry to get it by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Package {
    /// The package release.
    pub id: PackageId,
    /// Where to ask for it, and how.
    pub registry: Registry,
    /// The digest the tarball must have.
    pub integrity: Integrity,
}

/// A value that can be followed by `.fetch()`.
#[diagnostic::on_unimplemented(
    message = "`fetch` needs pinned packages: `{Self}` names none",
    label = "nothing here is pinned yet",
    note = "resolve and pin first: `.resolve().map(Resolved::pin).fetch()`"
)]
pub trait Packages {
    /// The packages to put into the cache.
    fn packages(&self) -> Vec<Package>;

    /// What to do with a tarball that is not the one pinned.
    fn tarball_change_policy(&self) -> TarballChangePolicy {
        TarballChangePolicy::default()
    }
}

/// Whether the world had to download a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchStatus {
    /// It was downloaded now.
    Downloaded,
    /// The cache had it.
    Cached,
}

/// What an unpacked package is: a library has `customElements`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageKind {
    /// A package with custom elements.
    Library,
    /// A package that is a script.
    Script,
}

/// What the world made of one package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchOutcome {
    /// Whether it was downloaded now.
    pub status: FetchStatus,
    /// What it is.
    pub kind: PackageKind,
}
