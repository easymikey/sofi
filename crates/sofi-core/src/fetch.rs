//! Package cache requests, unpacked files and fetch errors.

use std::path::PathBuf;

use sofi_types::{
    integrity::Integrity,
    package_name::{PackageId, PackageName},
    pin::{Pin, PinDiff, Pins},
    registry_url::RegistryUrl,
};

use crate::{
    diagnostics,
    file::Cause,
    registries::{Registries, Registry},
    registry::LegacyShasum,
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

impl diagnostics::Diagnostic for CertificateError {
    fn details(&self) -> diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::UnknownIssuer => Details::registered("SOFI0311"),
            Self::Rejected => Details::registered("SOFI0312"),
        }
    }
}

/// Why a registry did not hand something over.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    /// The registry could not be reached.
    #[error("{} did not answer for {name}", registry.as_str())]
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
    /// configured route for its scope: a private registry may serve it.
    #[error("package {name} was not found on {}", registry.authority())]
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
        help: Box<str>,
    },
    /// The registry sent a packument that is not one.
    #[error("the packument of {name} from {} is not valid", registry.authority())]
    NotPackument {
        /// The package asked for.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The registry supplies only a legacy shasum for the pinned release.
    #[error(transparent)]
    LegacyShasum(#[from] LegacyShasum),
    /// The packument does not list the release.
    #[error("{} lists no version {} of {}", registry.authority(), id.version, id.name)]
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
    Archive {
        /// The package asked for.
        name: PackageName,
        /// What the world said.
        #[source]
        cause: Cause,
    },
}

impl diagnostics::Diagnostic for RegistryError {
    fn details(&self) -> diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::NoAnswer { .. } => Details::registered("SOFI0310"),
            Self::Certificate { reason, .. } => reason.details(),
            Self::NotFound { .. } => Details::coded("SOFI0313"),
            Self::NotFoundUnrouted { name, .. } => Details::coded("SOFI0314").with_help(format!(
                "if {0} is private, run `sofi registry set {0} <URL>` or configure [registries] in sofi.toml / Cargo.toml",
                name.scope().unwrap_or_default()
            )),
            Self::Unauthorized { help, .. } => Details::coded("SOFI0315").with_help(help.as_ref()),
            Self::NotPackument { .. } => Details::registered("SOFI0316"),
            Self::LegacyShasum(inner) => inner.details(),
            Self::NoVersion { .. } => Details::registered("SOFI0317"),
            Self::Mismatch => Details::coded("SOFI0319"),
            Self::Archive { .. } => Details::registered("SOFI0320"),
        }
    }
}

/// Why a package did not get into the cache.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The tarball could not be downloaded.
    #[error("cannot download {id}")]
    Download {
        /// The package release.
        id: PackageId,
        /// Why the registry did not hand it over.
        #[source]
        source: RegistryError,
    },
    /// The cache could not take the unpacked package.
    #[error("cannot write {}", path.display())]
    Store {
        /// Where the package belongs in the cache.
        path: PathBuf,
        /// What the world said.
        #[source]
        cause: Cause,
    },
    /// There is no cache directory to put the package in.
    #[error("there is no cache directory")]
    NoCache,
    /// The tarball is not the one pinned.
    #[error("the registry changed the tarball of {0}")]
    Changed(PackageId),
}

impl diagnostics::Diagnostic for Error {
    fn details(&self) -> diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Download { source, .. } => source.details().caused_by(source),
            Self::Store { .. } => Details::registered("SOFI0321"),
            Self::NoCache => Details::registered("SOFI0322"),
            Self::Changed(_) => Details::registered("SOFI0323"),
        }
    }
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

/// The flag `--accept-tarball-change`.
impl From<bool> for TarballChangePolicy {
    fn from(accept: bool) -> Self {
        tarball_change_policy(accept)
    }
}

const fn tarball_change_policy(accept: bool) -> TarballChangePolicy {
    if accept { TarballChangePolicy::Accept } else { TarballChangePolicy::Refuse }
}

// A caller can construct Updated without going through Pins::diff.
fn repacked(diff: &PinDiff) -> Option<(&PackageName, &Pin)> {
    match diff {
        PinDiff::Added(..) | PinDiff::Removed(..) => None,
        PinDiff::Repacked { name, to, .. } => Some((name, to)),
        PinDiff::Updated { name, from, to } => {
            (from.version == to.version && from.integrity != to.integrity).then_some((name, to))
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
        match (self, repacked(&diff)) {
            (Self::Refuse, Some(pin)) => Err(Error::Changed(pin.into())),
            (Self::Accept, _) | (Self::Refuse, None) => Ok(diff),
        }
    }

    pub(crate) fn checked_changes(self, old: &Pins, new: &Pins) -> Result<Vec<PinDiff>, Error> {
        old.diff(new).map(|change| self.allow(change)).collect()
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
    use crate::diagnostics::Diagnostic as _;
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
        assert_eq!(error.code().unwrap(), code);
        assert_eq!(error.diagnostic_source().unwrap().code().unwrap(), code);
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
        assert_eq!(refusal.code().unwrap(), "SOFI0323");
        assert_eq!(RegistryError::Mismatch.code().unwrap(), "SOFI0319");
    }

    #[test]
    fn guarantee_an_updated_label_cannot_disguise_a_repack() {
        let change = PinDiff::Updated {
            name: "lit".parse().unwrap(),
            from: Pin {
                version: "3.0.0+old".parse().unwrap(),
                integrity: "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".parse().unwrap(),
            },
            to: Pin {
                version: "3.0.0+new".parse().unwrap(),
                integrity: "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=".parse().unwrap(),
            },
        };
        let refused = TarballChangePolicy::Refuse.allow(change.clone()).unwrap_err();
        assert_eq!(refused.code(), Some("SOFI0323"));
        assert_eq!(TarballChangePolicy::Accept.allow(change.clone()).unwrap(), change);
    }

    #[test]
    fn surviving_resolution_failure_keeps_the_private_scope_hint() {
        let error = ResolutionFailure::from(RegistryError::NotFoundUnrouted {
            name: "@acme/ui".parse().unwrap(),
            registry: RegistryUrl::npmjs(),
        });
        assert_eq!(error.code().unwrap(), "SOFI0314");
        assert!(error.help().unwrap().to_string().contains("sofi registry set @acme"));
    }
}
