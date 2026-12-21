//! Fetching: what a value wants in the cache, what the world unpacked, and
//! how asking a registry fails.

use std::path::PathBuf;

use sofi_types::{
    integrity::Integrity,
    package_name::{PackageId, PackageName},
    pin::{PinDiff, Pins},
    registry_url::RegistryUrl,
};

use crate::{
    diagnostics,
    file::Cause,
    npmrc::{Registries, Registry},
    registry::LegacyShasum,
};

/// Why the HTTP client rejected a registry certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum CertificateError {
    /// The issuer is not trusted.
    #[error("certificate has an unknown issuer")]
    #[diagnostic(code(SOFI0311), help("{}", diagnostics::registry::ISSUER))]
    UnknownIssuer,
    /// The certificate did not pass verification.
    #[error("certificate was rejected")]
    #[diagnostic(code(SOFI0312), help("{}", diagnostics::registry::CERTIFICATE))]
    Rejected,
}

/// Why a registry did not hand something over.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum RegistryError {
    /// The registry could not be reached.
    #[error("{} did not answer for {name}", registry.as_str())]
    #[diagnostic(code(SOFI0310), help("{}", diagnostics::registry::NETWORK))]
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
    #[diagnostic(forward(reason))]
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
    #[diagnostic(code(SOFI0313))]
    NotFound {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The registry has no package of that name, which is scoped and has no
    /// `.npmrc` line routing its scope: a private registry may serve it.
    #[error("package {name} was not found on {}", registry.authority())]
    #[diagnostic(code(SOFI0314), help("if {0} is private, add the line {0}:registry=<URL> to .npmrc", name.scope().unwrap_or_default()))]
    NotFoundUnrouted {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The responding server refused access to the package.
    #[error("{authority} returned HTTP {status} for {name}")]
    #[diagnostic(code(SOFI0315))]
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
    #[diagnostic(code(SOFI0316), help("{}", diagnostics::registry::PACKUMENT))]
    NotPackument {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The registry supplies only a legacy shasum for the pinned release.
    #[error(transparent)]
    #[diagnostic(transparent)]
    LegacyShasum(#[from] LegacyShasum),
    /// The packument does not list the release.
    #[error("{} lists no version {} of {}", registry.authority(), id.version, id.name)]
    #[diagnostic(code(SOFI0317), help("{}", diagnostics::registry::VERSION))]
    NoVersion {
        /// The package release asked for.
        id: PackageId,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The tarball is not the one the digest names.
    #[error("the tarball does not match its pinned integrity")]
    #[diagnostic(code(SOFI0319))]
    Mismatch,
    /// The tarball is not a readable archive.
    #[error("the tarball of {name} is not a readable archive")]
    #[diagnostic(code(SOFI0320), help("{}", diagnostics::registry::ARCHIVE))]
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
    #[diagnostic(forward(source))]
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
    #[diagnostic(code(SOFI0321), help("{}", diagnostics::registry::STORE))]
    Store {
        /// Where the package belongs in the cache.
        path: PathBuf,
        /// What the world said.
        #[source]
        cause: Cause,
    },
    /// There is no cache directory to put the package in.
    #[error("there is no cache directory")]
    #[diagnostic(code(SOFI0322), help("{}", diagnostics::registry::CACHE))]
    NoCache,
    /// The tarball is not the one pinned.
    #[error("the registry changed the tarball of {0}")]
    #[diagnostic(code(SOFI0323), help("{}", diagnostics::registry::CHANGED))]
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
        tarball_change_policy(accept)
    }
}

const fn tarball_change_policy(accept: bool) -> TarballChangePolicy {
    if accept { TarballChangePolicy::Accept } else { TarballChangePolicy::Refuse }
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

/// Turns the project's pins into fetch requests, using the registry route for each name.
pub(crate) fn pinned_packages(pins: &Pins, registries: &Registries) -> Vec<Package> {
    pins.iter()
        .map(|(name, pin)| Package {
            id: PackageId::from((name, pin)),
            registry: registries.of(name),
            integrity: pin.integrity.clone(),
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use miette::Diagnostic as _;
    use rstest::rstest;
    use sofi_types::{
        package_name::PackageId,
        pin::{Pin, PinDiff},
        range::Version,
        registry_url::RegistryUrl,
    };

    use crate::{
        diagnostics, error,
        fetch::{CertificateError, Error, RegistryError, TarballChangePolicy},
        plan::ResolutionFailure,
    };

    #[rstest]
    #[case::issuer(CertificateError::UnknownIssuer, "SOFI0311")]
    #[case::rejected(CertificateError::Rejected, "SOFI0312")]
    fn failed_download_keeps_the_certificate_reason_and_cause(
        #[case] reason: CertificateError,
        #[case] code: &str,
    ) {
        let id =
            PackageId { name: "lit".parse().unwrap(), version: Version::parse("3.0.0").unwrap() };
        let source = RegistryError::Certificate {
            name: id.name.clone(),
            registry: RegistryUrl::npmjs(),
            reason,
        };
        let error = error::Error::from(Error::Download { id, source });
        assert_eq!(error.code().unwrap().to_string(), code);
        assert_eq!(error.diagnostic_source().unwrap().code().unwrap().to_string(), code);
        assert_eq!(error.help().unwrap().to_string(), diagnostics::lookup(code).unwrap().help);
    }

    #[test]
    fn refusing_a_repack_is_not_a_download_integrity_failure() {
        let pin = |digest: &str| Pin {
            version: Version::parse("3.0.0").unwrap(),
            integrity: digest.parse().unwrap(),
        };
        let change = PinDiff::Repacked {
            name: "lit".parse().unwrap(),
            from: pin("sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
            to: pin("sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="),
        };
        let refusal = TarballChangePolicy::Refuse.allow(change).unwrap_err();
        assert_eq!(refusal.code().unwrap().to_string(), "SOFI0323");
        assert_eq!(RegistryError::Mismatch.code().unwrap().to_string(), "SOFI0319");
    }

    #[test]
    fn surviving_resolution_failure_keeps_the_private_scope_hint() {
        let error = ResolutionFailure::from(RegistryError::NotFoundUnrouted {
            name: "@acme/ui".parse().unwrap(),
            registry: RegistryUrl::npmjs(),
        });
        assert_eq!(error.code().unwrap().to_string(), "SOFI0314");
        assert!(error.help().unwrap().to_string().contains("@acme:registry="));
    }
}
