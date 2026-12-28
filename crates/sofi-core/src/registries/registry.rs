//! A registry endpoint and its authentication and TLS policy.

use alloc::collections::BTreeMap;

use sofi_types::registry_url::{RegistryUrl, TarballUrl};

use crate::{
    registries::{
        Tokens,
        registry::CertificateVerification::{Relaxed, Required},
    },
    secret::Bearer,
};

/// The registry a package is asked from, and the scoped tokens a request
/// to it may take.
///
/// # Examples
///
/// ```
/// # use sofi_core::{registries::Registry, registry_url::RegistryUrl};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let registry = Registry::new(RegistryUrl::npmjs(), Default::default());
/// let z = Registry::new(RegistryUrl::try_from("https://z.dev")?, Default::default());
/// assert!(registry < z);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Registry {
    /// The registry to ask.
    pub url: RegistryUrl,
    /// Scoped tokens: a tarball may sit under another path than the registry.
    pub tokens: Tokens,
    pub(in crate::registries) verification: CertificateVerification,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TlsVerification {
    #[default]
    Required,
    Relaxed,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::registries) enum CertificateVerification {
    Required,
    Relaxed { nested: BTreeMap<String, TlsVerification> },
}

impl Registry {
    /// A registry that verifies TLS certificates.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_core::{registries::Registry, registry_url::RegistryUrl};
    /// assert!(Registry::new(RegistryUrl::npmjs(), Default::default()).strict_ssl());
    /// ```
    #[must_use]
    pub const fn new(url: RegistryUrl, tokens: Tokens) -> Self {
        Self { url, tokens, verification: Required }
    }

    /// Whether this registry requires TLS certificate verification.
    #[must_use]
    pub const fn strict_ssl(&self) -> bool {
        matches!(self.verification, Required)
    }

    /// Whether an HTTPS request may use this registry's certificate exception.
    /// A more specific configured endpoint chooses its own verification policy.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{registries::Registry, registry_url::RegistryUrl};
    /// let registry = Registry::new(RegistryUrl::npmjs(), Default::default());
    /// assert!(!registry.allows_unverified_https("registry.npmjs.org", "/lit"));
    /// ```
    #[must_use]
    pub fn allows_unverified_https(&self, authority: &str, path: &str) -> bool {
        match &self.verification {
            Required => false,
            Relaxed { nested } => relaxed_https_path(&self.url, nested, authority, path),
        }
    }

    /// The token for a request to the registry itself, if one is configured.
    #[must_use]
    pub fn token(&self) -> Option<&Bearer> {
        let base = self.url.as_str().split(['?', '#']).next()?.trim_end_matches('/');
        self.tokens.for_url(&format!("{base}/"))
    }

    /// The token for the download of `tarball`, if a configured credential
    /// prefixes its URL: only a host and path with a credential gets it.
    #[must_use]
    pub fn tarball_token(&self, tarball: &TarballUrl) -> Option<&Bearer> {
        self.tokens.for_url(tarball.as_str())
    }
}

fn relaxed_https_path(
    origin: &RegistryUrl,
    nested: &BTreeMap<String, TlsVerification>,
    authority: &str,
    path: &str,
) -> bool {
    let below = |base: &str| path.strip_prefix(base).is_some_and(|rest| rest.starts_with('/'));
    origin.as_str().starts_with("https://")
        && authority.eq_ignore_ascii_case(origin.authority())
        && below(origin.path())
        && nested
            .iter()
            .filter(|(base, _)| path == base.as_str() || below(base))
            .max_by_key(|(base, _)| base.len())
            .is_none_or(|(_, policy)| *policy == TlsVerification::Relaxed)
}
