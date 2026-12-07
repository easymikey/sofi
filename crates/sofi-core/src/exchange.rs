//! What a plan cannot go on without ([`Request`]) and what the shell brought
//! back ([`Responses`]). The plan only asks the answers; the shell, which
//! reaches files and sockets, fills them one need at a time and plans again.

use alloc::collections::BTreeMap;
use std::path::PathBuf;

pub use crate::command::generate::{
    RunOptions,
    work::{CodegenChanges, CodegenRequest, CodegenResponse, CustomDataOutputs, GenerationJob},
};
use crate::{
    advisory::AdvisoryRecord,
    elements,
    fetch::{self, FetchOutcome, Package, RegistryError, TarballChangePolicy},
    file::{self, Dir, File},
    integrity::Integrity,
    npmrc::Tokens,
    package_name::{PackageId, PackageName},
    registry_url::{RegistryUrl, TarballUrl},
    secret::{Bearer, Text},
};

/// What the cache holds under a digest.
///
/// # Examples
///
/// ```
/// # use sofi_core::exchange::InCache;
/// assert_ne!(InCache::Absent, InCache::NoCache);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InCache {
    /// It is there, unpacked in this directory.
    Dir(PathBuf),
    /// The cache does not hold it.
    Absent,
    /// The world has no cache directory at all.
    NoCache,
}

/// A value that can be followed by `.cached()`: it names the digests it wants
/// to know the cache state of.
#[diagnostic::on_unimplemented(
    message = "`cached` needs cache keys: `{Self}` names none",
    label = "this value has no cache keys to look up",
    note = "`.cached()` goes on a value with `impl exchange::CacheKeys`"
)]
pub trait CacheKeys {
    /// The digests to look up.
    fn cache_keys(&self) -> Vec<Integrity>;
}

/// The registry a package is asked from, and the tokens of `.npmrc` a request
/// to it may take.
///
/// # Examples
///
/// ```
/// # use sofi_core::{exchange::Registry, registry_url::RegistryUrl};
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
    /// Every token of `.npmrc`: a tarball may sit under another path than the registry.
    pub tokens: Tokens,
    pub(crate) verification: CertificateVerification,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CertificateVerification {
    Required,
    Relaxed { nested: BTreeMap<String, bool> },
}

impl Registry {
    /// A registry that verifies TLS certificates.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_core::{exchange::Registry, registry_url::RegistryUrl};
    /// assert!(Registry::new(RegistryUrl::npmjs(), Default::default()).strict_ssl());
    /// ```
    #[must_use]
    pub const fn new(url: RegistryUrl, tokens: Tokens) -> Self {
        Self { url, tokens, verification: CertificateVerification::Required }
    }

    /// Whether this registry requires TLS certificate verification.
    #[must_use]
    pub const fn strict_ssl(&self) -> bool {
        matches!(self.verification, CertificateVerification::Required)
    }

    /// Whether an HTTPS request may use this registry's certificate exception.
    /// A more specific configured endpoint chooses its own verification policy.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{exchange::Registry, registry_url::RegistryUrl};
    /// let registry = Registry::new(RegistryUrl::npmjs(), Default::default());
    /// assert!(!registry.allows_unverified_https("registry.npmjs.org", "/lit"));
    /// ```
    #[must_use]
    pub fn allows_unverified_https(&self, authority: &str, path: &str) -> bool {
        use CertificateVerification::{Relaxed, Required};
        match &self.verification {
            Required => false,
            Relaxed { nested } => relaxed_https_path(&self.url, nested, authority, path),
        }
    }

    /// The token for a request to the registry itself, if `.npmrc` has one.
    #[must_use]
    pub fn token(&self) -> Option<&Bearer> {
        let base = self.url.as_str().split(['?', '#']).next()?.trim_end_matches('/');
        self.tokens.for_url(&format!("{base}/"))
    }

    /// The token for the download of `tarball`, if a key of `.npmrc` prefixes
    /// its URL: only a host with a key gets a token.
    #[must_use]
    pub fn tarball_token(&self, tarball: &TarballUrl) -> Option<&Bearer> {
        self.tokens.for_url(tarball.as_str())
    }
}

fn relaxed_https_path(
    origin: &RegistryUrl,
    nested: &BTreeMap<String, bool>,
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
            .is_none_or(|(_, strict)| !strict)
}

/// Something outside the process a plan has to know before it can go on.
/// Each need has its own answer field in [`Responses`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// A file.
    Read(PathBuf),
    /// Files: all those a plan names that the shell has not read yet; each
    /// answers like a [`Request::Read`].
    Reads(Vec<PathBuf>),
    /// Where the dir is, and the files under it, relative to it.
    List(Dir),
    /// The `.npmrc` of this directory over the user's.
    Npmrc(PathBuf),
    /// What the registry of `registry` says of `name`, as sent.
    Packument {
        /// The package.
        name: PackageName,
        /// Where to ask, and how.
        registry: Registry,
    },
    /// What the registry of `registry` warns of the release `id`.
    Advisories {
        /// The package release.
        id: PackageId,
        /// Where to ask, and how.
        registry: Registry,
    },
    /// Download, verify and unpack unless the cache has it.
    Fetch {
        /// The package.
        package: Box<Package>,
        /// What to do when the tarball is not the one pinned.
        tarball_change_policy: TarballChangePolicy,
    },
    /// Where the cache keeps the package with that digest, when it has it.
    Cached(Integrity),
    /// Compare the selected elements of two manifests.
    CompareManifests(elements::ManifestComparison),
    /// The mistakes of markup files, against the elements of a manifest.
    Lint(elements::LintRequest),
    /// The code of the jobs of a config file, planned by the generator.
    Generate(Box<CodegenRequest>),
}

/// Everything the shell has brought so far, one map per kind of [`Request`].
///
/// # Examples
///
/// ```
/// # use sofi_core::exchange::Responses;
/// assert!(Responses::default().read.is_empty());
/// ```
#[derive(Debug, Clone, Default)]
pub struct Responses {
    /// The files read.
    pub read: BTreeMap<PathBuf, Result<File, file::Error>>,
    /// The directories listed: where each is, and its files relative to it.
    pub list: BTreeMap<Dir, Result<(PathBuf, Vec<PathBuf>), file::Error>>,
    /// The `.npmrc` texts, by directory.
    pub npmrc: BTreeMap<PathBuf, Result<Text, file::Error>>,
    /// The packuments, as sent.
    pub packument: BTreeMap<(PackageName, Registry), Result<String, RegistryError>>,
    /// Registry warnings in response order, keyed by the requested release and registry.
    pub advisories: BTreeMap<(PackageId, Registry), Result<Vec<AdvisoryRecord>, RegistryError>>,
    /// The packages put into the cache.
    pub fetch: BTreeMap<(Package, TarballChangePolicy), Result<FetchOutcome, fetch::Error>>,
    /// What the cache holds, by digest.
    pub cached: BTreeMap<Integrity, InCache>,
    /// The diff or comparison error for each pair of manifests and its selection.
    pub manifest_diffs:
        BTreeMap<elements::ManifestComparison, Result<elements::ManifestDiff, elements::Error>>,
    /// The findings or manifest error for each lint request.
    pub lint: BTreeMap<elements::LintRequest, Result<Vec<elements::FileFinding>, elements::Error>>,
    /// What the generator planned, by the jobs asked.
    pub generate: BTreeMap<CodegenRequest, Result<CodegenResponse, Vec<String>>>,
}
