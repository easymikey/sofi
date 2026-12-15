//! What a plan cannot go on without ([`Request`]) and what the shell brought
//! back ([`Responses`]). The plan only asks the answers; the shell, which
//! reaches files and sockets, fills them one need at a time and plans again.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use std::{
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

pub use crate::command::generate::{
    RunOptions,
    work::{CodegenChanges, CodegenRequest, CodegenResponse, CustomDataOutputs, GenerationJob},
};
pub use crate::command::vendor::{
    VENDORED_FILE_MODE, VendorOutcome, VendorPlans, VendorRequest, VendorWrite, VendorWriteSource,
};
use crate::{
    advisory::AdvisoryRecord,
    elements,
    event::Event,
    fetch::{self, FetchOutcome, Package, RegistryError, TarballChangePolicy},
    file::{self, CopyPair, CopyStatus, Dir, File},
    integrity::Integrity,
    npmrc::Tokens,
    package_name::{PackageId, PackageName},
    registry::{self, Packument},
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Request {
    /// A file.
    Read(PathBuf),
    /// Compare a source file with its destination without buffering contents.
    CopyCheck(CopyPair),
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
    /// Vendor or bundle packages via Oxc in the shell.
    Vendor(Box<VendorRequest>),
}

/// A deterministic batch of independent [`Request`]s a round stops at together.
pub type Requests = BTreeSet<Request>;

mod sealed {
    pub(crate) trait Sealed {}
}

/// Sealed GADT mapping each query key to its response table, output type,
/// [`Request`] constructor, and optional progress [`Event`].
pub(crate) trait Query: sealed::Sealed + Ord + Clone {
    type Key: Ord;
    type Output: Clone;

    fn key(&self) -> &Self::Key;
    fn table(responses: &Responses) -> &BTreeMap<Self::Key, Self::Output>;
    fn into_request(self) -> Request;
    fn event(&self) -> Option<Event>;
}

/// Query key for reading a file path from [`Responses::read`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReadPath(pub(crate) PathBuf);

/// Query key for reading `.npmrc` routing from [`Responses::npmrc`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct NpmrcDir(pub(crate) PathBuf);

macro_rules! impl_queries {
    ($(
        $ty:ty => {
            key: $key:ty,
            output: $out:ty,
            table: $table:ident,
            key_ref: |$self_key:ident| $key_expr:expr,
            request: $req_expr:expr,
            event: $ev_expr:expr,
        }
    ),* $(,)?) => {
        $(
            impl sealed::Sealed for $ty {}
            impl Query for $ty {
                type Key = $key;
                type Output = $out;

                fn key(&self) -> &Self::Key {
                    let $self_key = self;
                    $key_expr
                }

                fn table(responses: &Responses) -> &BTreeMap<Self::Key, Self::Output> {
                    &responses.$table
                }

                fn into_request(self) -> Request {
                    ($req_expr)(self)
                }

                fn event(&self) -> Option<Event> {
                    ($ev_expr)(self)
                }
            }
        )*
    };
}

impl_queries! {
    ReadPath => {
        key: PathBuf,
        output: Result<File, file::Error>,
        table: read,
        key_ref: |q| &q.0,
        request: |q: Self| Request::Read(q.0),
        event: |q: &Self| Some(Event::Reading(q.0.clone())),
    },
    CopyPair => {
        key: Self,
        output: Result<CopyStatus, file::Error>,
        table: copy_check,
        key_ref: |q| q,
        request: Request::CopyCheck,
        event: |_| None,
    },
    NpmrcDir => {
        key: PathBuf,
        output: Result<Text, file::Error>,
        table: npmrc,
        key_ref: |q| &q.0,
        request: |q: Self| Request::Npmrc(q.0),
        event: |q: &Self| Some(Event::Npmrc(q.0.clone())),
    },
    Dir => {
        key: Self,
        output: Result<(PathBuf, Vec<PathBuf>), file::Error>,
        table: list,
        key_ref: |q| q,
        request: Self::into_dir_request,
        event: |q: &Self| Some(Event::Listing(q.clone())),
    },
    (PackageName, Registry) => {
        key: Self,
        output: Result<String, RegistryError>,
        table: packument,
        key_ref: |q| q,
        request: |(name, registry)| Request::Packument { name, registry },
        event: |(name, registry): &Self| Some(Event::LookingUp {
            name: name.clone(),
            registry: registry.url.clone(),
        }),
    },
    (PackageId, Registry) => {
        key: Self,
        output: Result<Vec<AdvisoryRecord>, RegistryError>,
        table: advisories,
        key_ref: |q| q,
        request: |(id, registry)| Request::Advisories { id, registry },
        event: |(id, registry): &Self| Some(Event::Auditing {
            id: id.clone(),
            registry: registry.url.clone(),
        }),
    },
    (Package, TarballChangePolicy) => {
        key: Self,
        output: Result<FetchOutcome, fetch::Error>,
        table: fetch,
        key_ref: |q| q,
        request: |(package, tarball_change_policy)| Request::Fetch {
            package: Box::new(package),
            tarball_change_policy,
        },
        event: |_| None,
    },
    Integrity => {
        key: Self,
        output: InCache,
        table: cached,
        key_ref: |q| q,
        request: Request::Cached,
        event: |_| None,
    },
    elements::ManifestComparison => {
        key: Self,
        output: Result<elements::ManifestDiff, elements::Error>,
        table: manifest_diffs,
        key_ref: |q| q,
        request: Request::CompareManifests,
        event: |q: &Self| Some(Event::Describing(q.after.clone())),
    },
    elements::LintRequest => {
        key: Self,
        output: Result<Vec<elements::FileFinding>, elements::Error>,
        table: lint,
        key_ref: |q| q,
        request: Request::Lint,
        event: |q: &Self| {
            q.targets
                .first()
                .map(|target| Event::Describing(elements::Manifest::File(target.manifest.clone())))
        },
    },
    CodegenRequest => {
        key: Self,
        output: Result<CodegenResponse, Vec<String>>,
        table: generate,
        key_ref: |q| q,
        request: |q| Request::Generate(Box::new(q)),
        event: |_| None,
    },
    VendorRequest => {
        key: Self,
        output: Result<VendorOutcome, Vec<String>>,
        table: vendor,
        key_ref: |q| q,
        request: |q| Request::Vendor(Box::new(q)),
        event: |_| None,
    },
}

impl Dir {
    const fn into_dir_request(self) -> Request {
        Request::List(self)
    }
}

type ParsedPackument = Result<Arc<Packument>, Arc<registry::Error>>;

#[derive(Debug, Clone)]
struct MemoEntry {
    raw: String,
    parsed: ParsedPackument,
}

/// Shared memo of parsed packuments keyed by `(PackageName, RegistryUrl)` so
/// each packument JSON is parsed at most once across rounds.
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::disallowed_types,
    reason = "memoizes parsed packuments across pure replay rounds without changing &Responses"
)]
pub struct PackumentMemo {
    entries: Arc<Mutex<BTreeMap<(PackageName, RegistryUrl), MemoEntry>>>,
    #[cfg(test)]
    parses: Arc<core::sync::atomic::AtomicUsize>,
}

impl PackumentMemo {
    /// Returns the memoized [`Arc<Packument>`] when `text` matches what was parsed
    /// for `(name, registry)`, otherwise parses once and caches the result.
    pub(crate) fn get_or_parse(
        &self,
        name: &PackageName,
        registry: &RegistryUrl,
        text: &str,
    ) -> Result<Arc<Packument>, registry::Error> {
        memo_get_or_parse(self, name, registry, text)
    }

    #[cfg(test)]
    pub(crate) fn parse_count(&self) -> usize {
        self.parses.load(core::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn cached_packument(
        &self,
        name: &PackageName,
        registry: &RegistryUrl,
    ) -> Option<Arc<Packument>> {
        let cache = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        cache.get(&(name.clone(), registry.clone()))?.parsed.as_ref().ok().map(Arc::clone)
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "memoize parsed packuments across rounds in an internal cache"
)]
#[expect(
    clippy::arc_with_non_send_sync,
    reason = "Packument holds Rc<Release> in read-only registry.rs; Arc<Packument> shares parsed values across rounds"
)]
fn memo_get_or_parse(
    memo: &PackumentMemo,
    name: &PackageName,
    registry: &RegistryUrl,
    text: &str,
) -> Result<Arc<Packument>, registry::Error> {
    let key = (name.clone(), registry.clone());
    let mut cache = memo.entries.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(cached) = cache.get(&key).filter(|entry| entry.raw == text) {
        return clone_memo_result(&cached.parsed, name, registry);
    }
    #[cfg(test)]
    let _prev: usize = memo.parses.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let parsed = match text.parse::<Packument>() {
        Ok(packument) => Ok(Arc::new(packument)),
        Err(source) => Err(Arc::new(registry::Error::Packument {
            name: name.clone(),
            registry: registry.clone(),
            source,
        })),
    };
    drop(cache.insert(key, MemoEntry { raw: text.to_owned(), parsed: parsed.clone() }));
    clone_memo_result(&parsed, name, registry)
}

fn clone_memo_result(
    parsed: &ParsedPackument,
    name: &PackageName,
    registry: &RegistryUrl,
) -> Result<Arc<Packument>, registry::Error> {
    match parsed {
        Ok(packument) => Ok(Arc::clone(packument)),
        Err(error) => {
            let registry::Error::Packument { source, .. } = error.as_ref();
            Err(registry::Error::Packument {
                name: name.clone(),
                registry: registry.clone(),
                source: serde::de::Error::custom(source),
            })
        }
    }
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
    /// Source-to-destination file comparisons without buffered bytes.
    pub copy_check: BTreeMap<CopyPair, Result<CopyStatus, file::Error>>,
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
    /// What `--used` / `--bundle` vendoring planned.
    pub vendor: BTreeMap<VendorRequest, Result<VendorOutcome, Vec<String>>>,
    /// Parsed packuments memoized across rounds.
    pub packument_memo: PackumentMemo,
}
